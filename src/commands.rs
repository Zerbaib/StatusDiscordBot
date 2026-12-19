//! Slash commands. All of them are restricted to the owner (YOUR_ID) and answer privately.

use crate::{embeds, store, Ctx, Data, Error};
use anyhow::bail;
use poise::serenity_prelude::{
    AutocompleteChoice, CreateAutocompleteResponse, CreateEmbed, CreateMessage,
};
use poise::CreateReply;
use std::sync::Arc;
use tracing::{error, warn};

pub fn all() -> Vec<poise::Command<Arc<Data>, Error>> {
    vec![add(), remove(), maintenance(), list()]
}

#[derive(Debug, Clone, Copy, poise::ChoiceParameter)]
pub enum Mode {
    #[name = "idle"]
    Idle,
    #[name = "not_here"]
    NotHere,
}

async fn server_names(ctx: Ctx<'_>, partial: &str) -> CreateAutocompleteResponse {
    let partial = partial.to_lowercase();
    let choices = ctx
        .data()
        .store
        .snapshot()
        .await
        .into_iter()
        .filter(|s| s.name.to_lowercase().contains(&partial))
        .take(25)
        .map(|s| AutocompleteChoice::new(s.name.clone(), s.name))
        .collect();
    CreateAutocompleteResponse::new().set_choices(choices)
}

/// In RackLine mode the services are managed in RackLine, not here.
fn ping_mode_only(ctx: Ctx<'_>) -> Result<(), Error> {
    if ctx.data().rackline.is_some() {
        bail!(
            "The panel follows RackLine: publish or remove services in RackLine \
             (TUI: key `P`, GUI: Settings › Status page)."
        );
    }
    Ok(())
}

/// Sends the confirmation embed by DM, as the Python bot did, and answers in the channel.
async fn confirm(ctx: Ctx<'_>, embed: CreateEmbed) -> Result<(), Error> {
    if let Err(e) = ctx
        .author()
        .direct_message(ctx, CreateMessage::new().embed(embed.clone()))
        .await
    {
        warn!("cannot DM the owner: {e}");
    }
    ctx.send(CreateReply::default().embed(embed).ephemeral(true))
        .await?;
    ctx.data().refresh.notify_one();
    Ok(())
}

/// Add a server to the list
#[poise::command(slash_command, owners_only)]
async fn add(
    ctx: Ctx<'_>,
    #[description = "Display name"] name: String,
    #[description = "IP address or hostname"] ip: String,
) -> Result<(), Error> {
    ping_mode_only(ctx)?;
    let (name, ip) = (name.trim().to_string(), ip.trim().to_string());
    if name.is_empty() || ip.is_empty() {
        bail!("Name and IP cannot be empty.");
    }
    ctx.data().store.add(&name, &ip).await?;
    confirm(ctx, embeds::added(&name, &ip)).await
}

/// Remove a server from the list
#[poise::command(slash_command, owners_only)]
async fn remove(
    ctx: Ctx<'_>,
    #[description = "Server to remove"]
    #[autocomplete = "server_names"]
    server: String,
) -> Result<(), Error> {
    ping_mode_only(ctx)?;
    let removed = ctx.data().store.remove(&server).await?;
    confirm(ctx, embeds::removed(&removed.name, &removed.ip)).await
}

/// Enable or disable maintenance mode for a server
#[poise::command(slash_command, owners_only)]
async fn maintenance(
    ctx: Ctx<'_>,
    #[description = "Server to change"]
    #[autocomplete = "server_names"]
    server: String,
    #[description = "idle (orange) or not_here (grey)"] option: Mode,
) -> Result<(), Error> {
    ping_mode_only(ctx)?;
    let (name, enabled) = ctx
        .data()
        .store
        .update(|list| {
            let Some(i) = store::find(list, &server) else {
                bail!("Server `{server}` not found.");
            };
            let s = &mut list[i];
            let flag = match option {
                Mode::Idle => &mut s.maintenance,
                Mode::NotHere => &mut s.not_installed,
            };
            *flag = !*flag;
            let enabled = *flag;
            // A server that is no longer pinged must not keep a stale failure count.
            s.failures = 0;
            Ok((s.name.clone(), enabled))
        })
        .await?;
    let option_name = match option {
        Mode::Idle => "idle",
        Mode::NotHere => "not_here",
    };
    confirm(ctx, embeds::maintenance(&name, option_name, enabled)).await
}

/// Show the configured servers
#[poise::command(slash_command, owners_only)]
async fn list(ctx: Ctx<'_>) -> Result<(), Error> {
    if ctx.data().rackline.is_some() {
        let report = ctx.data().last_report.lock().await.clone();
        let embed = match report {
            None => CreateEmbed::new()
                .title("RackLine")
                .description("No report read from RackLine yet."),
            Some(r) => {
                let body = r
                    .services()
                    .map(|s| {
                        format!(
                            "`{}` **{}** ({}, {}): {}",
                            s.id,
                            s.nom,
                            s.groupe,
                            s.kind,
                            s.etat.replace('_', " ")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let body: String = body.chars().take(4000).collect();
                CreateEmbed::new()
                    .title(format!("{} services in RackLine", r.global.total))
                    .description(if body.is_empty() {
                        "No service published in RackLine.".to_string()
                    } else {
                        body
                    })
            }
        };
        ctx.send(CreateReply::default().embed(embed).ephemeral(true))
            .await?;
        return Ok(());
    }
    let servers = ctx.data().store.snapshot().await;
    let body = if servers.is_empty() {
        "No server yet. Use `/add`.".to_string()
    } else {
        servers
            .iter()
            .map(|s| {
                let mut flags = Vec::new();
                if s.maintenance {
                    flags.push("maintenance");
                }
                if s.not_installed {
                    flags.push("not installed");
                }
                if s.alert {
                    flags.push("down");
                }
                let flags = if flags.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", flags.join(", "))
                };
                format!("**{}**: `{}`{}", s.name, s.ip, flags)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let embed = CreateEmbed::new()
        .title(format!("{} servers", servers.len()))
        .description(body);
    ctx.send(CreateReply::default().embed(embed).ephemeral(true))
        .await?;
    Ok(())
}

pub async fn on_error(err: poise::FrameworkError<'_, Arc<Data>, Error>) {
    match err {
        poise::FrameworkError::Command { error, ctx, .. } => {
            let reply = CreateReply::default()
                .content(format!("❌ {error}"))
                .ephemeral(true);
            if let Err(e) = ctx.send(reply).await {
                error!("cannot report error `{error}`: {e}");
            }
        }
        poise::FrameworkError::NotAnOwner { ctx, .. } => {
            let reply = CreateReply::default()
                .content("You are not authorized to execute this command.")
                .ephemeral(true);
            let _ = ctx.send(reply).await;
        }
        other => {
            if let Err(e) = poise::builtins::on_error(other).await {
                error!("error while handling an error: {e}");
            }
        }
    }
}
