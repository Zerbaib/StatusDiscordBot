//! StatusDiscordBot: pings a list of servers and keeps a status embed up to date
//! in a Discord channel. The owner gets a DM when a server goes down or comes back.

mod commands;
mod config;
mod embeds;
mod ping;
mod status;
mod store;

use anyhow::Result;
use config::{Config, LoadOutcome, CONFIG_PATH};
use poise::serenity_prelude as serenity;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::{Mutex, Notify};
use tracing::{error, info};

pub type Error = anyhow::Error;
pub type Ctx<'a> = poise::Context<'a, Arc<Data>, Error>;

pub struct Data {
    pub config: Mutex<Config>,
    pub store: store::Store,
    pub pinger: ping::Pinger,
    /// Wakes the status loop right away (after /add, /remove, /maintenance).
    pub refresh: Notify,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,serenity=warn,poise=warn".into()),
        )
        .init();

    if let Err(e) = run().await {
        error!("{e:#}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let config = match Config::load(Path::new(CONFIG_PATH))? {
        LoadOutcome::Ready(c) => c,
        LoadOutcome::Created(p) => {
            println!(
                "[101] {} was created\n[101] Fill it in, then start the bot again.",
                p.display()
            );
            std::process::exit(1);
        }
        LoadOutcome::NotConfigured => {
            println!(
                "[102] {CONFIG_PATH} still holds the template values (TOKEN, CHAN_ID, YOUR_ID)."
            );
            std::process::exit(1);
        }
    };

    let data = Arc::new(Data {
        store: store::Store::open(store::SERVERS_PATH)?,
        pinger: ping::Pinger::new()?,
        config: Mutex::new(config.clone()),
        refresh: Notify::new(),
    });

    let owner = serenity::UserId::new(config.your_id);
    let setup_data = data.clone();
    let framework = poise::Framework::builder()
        .options(poise::FrameworkOptions {
            commands: commands::all(),
            owners: HashSet::from([owner]),
            initialize_owners: false,
            on_error: |err| Box::pin(commands::on_error(err)),
            ..Default::default()
        })
        .setup(move |ctx, ready, framework| {
            Box::pin(async move {
                info!("Logged in as {}", ready.user.name);
                poise::builtins::register_globally(ctx, &framework.options().commands).await?;
                tokio::spawn(status::run(ctx.clone(), setup_data.clone()));
                Ok(setup_data)
            })
        })
        .build();

    let mut client =
        serenity::ClientBuilder::new(&config.token, serenity::GatewayIntents::non_privileged())
            .framework(framework)
            .await?;

    let shards = client.shard_manager.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            info!("Stopping…");
            shards.shutdown_all().await;
        }
    });

    client.start().await?;
    Ok(())
}
