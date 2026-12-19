//! The status loop. Ping mode: pings every server, sends alerts, edits the
//! status embed. RackLine mode: see `run_rackline`.

use crate::rackline::{self, Fetch, Link, Tracker};
use crate::{embeds, store::Server, Data};
use anyhow::Result;
use poise::serenity_prelude::{
    self as serenity, ActivityData, ChannelId, CreateEmbed, CreateMessage, EditMessage, MessageId,
    UserId,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinSet;
use tracing::{error, info, warn};

pub async fn run(ctx: serenity::Context, data: Arc<Data>) {
    if data.rackline.is_some() {
        return run_rackline(ctx, data).await;
    }
    let period = Duration::from_secs(data.config.lock().await.sec_loop.max(5));
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            _ = data.refresh.notified() => interval.reset(),
        }
        // An error in one round is logged; the loop keeps running.
        if let Err(e) = tick(&ctx, &data).await {
            error!("status update failed: {e:#}");
        }
    }
}

enum Alert {
    Down(String),
    Up(String),
}

async fn tick(ctx: &serenity::Context, data: &Arc<Data>) -> Result<()> {
    let (threshold, emojis, owner, channel) = {
        let c = data.config.lock().await;
        (
            c.fail_threshold.max(1),
            c.emojis.clone(),
            UserId::new(c.your_id),
            ChannelId::new(c.chan_id),
        )
    };

    // Ping every active server at the same time, without holding the lock.
    let mut jobs = JoinSet::new();
    for s in data.store.snapshot().await {
        if is_active(&s) {
            let data = data.clone();
            jobs.spawn(async move {
                let res = match &data.pinger {
                    Some(p) => p.ping(&s.ip).await,
                    None => Err(anyhow::anyhow!("no pinger")),
                };
                (s.name.to_lowercase(), res)
            });
        }
    }
    let mut results = HashMap::new();
    while let Some(job) = jobs.join_next().await {
        if let Ok((name, res)) = job {
            if let Err(e) = &res {
                warn!("{name}: {e:#}");
            }
            results.insert(name, res.ok());
        }
    }

    // Apply results to the current list (it may have changed while pinging).
    let (embed, alerts, count) = data
        .store
        .modify(|list| {
            let mut alerts = Vec::new();
            let mut dirty = false;
            let mut embed = CreateEmbed::new().title("Status of servers").colour(serenity::Colour::BLURPLE);
            for s in list.iter_mut() {
                let (status, ping) = if s.maintenance {
                    (emojis.idle.as_str(), "N/A".to_string())
                } else if !is_active(s) {
                    (emojis.not_here.as_str(), "N/A".to_string())
                } else {
                    match results.get(&s.name.to_lowercase()) {
                        None => (emojis.idle.as_str(), "pending".to_string()),
                        Some(Some(rtt)) => {
                            s.failures = 0;
                            if s.alert {
                                s.alert = false;
                                dirty = true;
                                alerts.push(Alert::Up(s.name.clone()));
                            }
                            (emojis.on.as_str(), format!("{:.2} ms", rtt.as_secs_f64() * 1000.0))
                        }
                        Some(None) => {
                            s.failures = s.failures.saturating_add(1);
                            if s.failures >= threshold && !s.alert {
                                s.alert = true;
                                dirty = true;
                                alerts.push(Alert::Down(s.name.clone()));
                            }
                            (emojis.off.as_str(), "N/A".to_string())
                        }
                    }
                };
                embed = embed.field(&s.name, format!("{status} With ``{ping}``"), false);
            }
            embed = embed.field(
                "Legend",
                format!(
                    "{} the server is online.\n{} the server is in maintenance.\n{} the server is offline.\n{} the server is not installed.",
                    emojis.on, emojis.idle, emojis.off, emojis.not_here
                ),
                false,
            );
            Ok(((embed, alerts, list.len()), dirty))
        })
        .await?;

    for alert in alerts {
        let (name, embed) = match &alert {
            Alert::Down(n) => (n, embeds::shutdown(n)),
            Alert::Up(n) => (n, embeds::boot(n)),
        };
        info!(
            "alert for {name}: {}",
            if matches!(alert, Alert::Down(_)) {
                "down"
            } else {
                "up"
            }
        );
        if let Err(e) = owner
            .direct_message(ctx, CreateMessage::new().embed(embed))
            .await
        {
            warn!("cannot DM the owner: {e}");
        }
    }

    ctx.set_activity(Some(ActivityData::watching(format!("{count} servers"))));
    publish(ctx, data, channel, embed, Vec::new()).await
}

// ------------------------------------------------------------ RackLine mode

/// Reads the RackLine API every `rackline.poll_s` seconds. The panel is edited
/// only when something changed (a new report, or the API going up or down),
/// and its "updated … ago" line is a Discord timestamp that stays live by itself.
async fn run_rackline(ctx: serenity::Context, data: Arc<Data>) {
    let (period, threshold, owner, channel, page) = {
        let c = data.config.lock().await;
        (
            Duration::from_secs(c.rackline.poll_s.max(5)),
            c.fail_threshold.max(1),
            UserId::new(c.your_id),
            ChannelId::new(c.chan_id),
            c.rackline.page(),
        )
    };
    let Some(client) = data.rackline.as_ref() else {
        return;
    };
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut tracker = Tracker::default();
    let mut failures = 0u32;
    let mut down_since: Option<i64> = None;
    let mut api_alerted = false;
    // What the panel currently shows: (report time, link state).
    let mut shown: Option<(i64, Link)> = None;

    loop {
        tokio::select! {
            _ = interval.tick() => {}
            _ = data.refresh.notified() => { interval.reset(); shown = None; }
        }

        let link = match client.fetch().await {
            Ok(Fetch::Report(report)) => {
                failures = 0;
                down_since = None;
                if api_alerted {
                    api_alerted = false;
                    dm(&ctx, owner, rackline::api_alert(false, "")).await;
                }
                for change in tracker.update(&report) {
                    info!("RackLine: {change:?}");
                    dm(&ctx, owner, rackline::alert(&change)).await;
                }
                let g = &report.global;
                let activity = if g.total == 0 {
                    "RackLine".to_string()
                } else {
                    format!("{}/{} services en ligne", g.en_ligne, g.total)
                };
                ctx.set_activity(Some(ActivityData::watching(activity)));
                *data.last_report.lock().await = Some(*report);
                Link::Ok
            }
            Ok(Fetch::Warming) => {
                failures = 0;
                down_since = None;
                Link::Warming
            }
            Err(e) => {
                failures += 1;
                warn!("RackLine API: {e:#}");
                let since = *down_since.get_or_insert_with(now);
                if failures >= threshold && !api_alerted {
                    api_alerted = true;
                    dm(&ctx, owner, rackline::api_alert(true, &format!("{e:#}"))).await;
                }
                // A single failed read does not grey out the panel.
                if failures < threshold && shown.is_some() {
                    continue;
                }
                Link::Down(since)
            }
        };

        let report = data.last_report.lock().await.clone();
        let key = (report.as_ref().map_or(0, |r| r.genere_a), link.clone());
        if shown.as_ref() == Some(&key) {
            continue;
        }
        let embed = rackline::panel(report.as_ref(), &link, page.as_deref());
        match publish(
            &ctx,
            &data,
            channel,
            embed,
            rackline::buttons(page.as_deref()),
        )
        .await
        {
            Ok(()) => shown = Some(key),
            Err(e) => error!("cannot update the panel: {e:#}"),
        }
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

async fn dm(ctx: &serenity::Context, owner: UserId, embed: CreateEmbed) {
    if let Err(e) = owner
        .direct_message(ctx, CreateMessage::new().embed(embed))
        .await
    {
        warn!("cannot DM the owner: {e}");
    }
}

/// `not_installed` servers and the legacy "not here" IP are never pinged.
fn is_active(s: &Server) -> bool {
    !s.maintenance && !s.not_installed && !s.ip.eq_ignore_ascii_case("not here")
}

/// Edits the status message, or posts a new one and remembers its id.
async fn publish(
    ctx: &serenity::Context,
    data: &Data,
    channel: ChannelId,
    embed: CreateEmbed,
    components: Vec<serenity::CreateActionRow>,
) -> Result<()> {
    let mut config = data.config.lock().await;
    if let Some(id) = config.msg_id {
        match channel
            .edit_message(
                ctx,
                MessageId::new(id),
                EditMessage::new()
                    .content("")
                    .embed(embed.clone())
                    .components(components.clone()),
            )
            .await
        {
            Ok(_) => return Ok(()),
            Err(e) if is_not_found(&e) => {
                info!("[301] status message {id} not found, posting a new one")
            }
            Err(e) => return Err(e.into()),
        }
    }
    let msg = channel
        .send_message(
            ctx,
            CreateMessage::new().embed(embed).components(components),
        )
        .await?;
    config.msg_id = Some(msg.id.get());
    config.save(std::path::Path::new(crate::config::CONFIG_PATH))?;
    info!("[302] new status message {} saved in config", msg.id);
    Ok(())
}

fn is_not_found(e: &serenity::Error) -> bool {
    matches!(
        e,
        serenity::Error::Http(serenity::HttpError::UnsuccessfulRequest(r)) if r.status_code.as_u16() == 404
    )
}
