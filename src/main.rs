//! StatusDiscordBot: keeps a status panel (one embed) up to date in a Discord
//! channel. The states come either from a RackLine status page (RackLine mode)
//! or from the bot's own pings. The owner gets a DM when something goes down or
//! comes back.

mod commands;
mod config;
mod embeds;
mod ping;
mod rackline;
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
    /// Ping mode only (`None` in RackLine mode).
    pub pinger: Option<ping::Pinger>,
    /// RackLine mode only.
    pub rackline: Option<rackline::Client>,
    /// Last report read from RackLine, for `/list`.
    pub last_report: Mutex<Option<rackline::Report>>,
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
        LoadOutcome::Ready(c) => *c,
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

    let (pinger, rackline) = if config.rackline.enabled() {
        info!("RackLine mode: {}", config.rackline.url.trim());
        (None, Some(rackline::Client::new(&config.rackline.url)?))
    } else {
        (Some(ping::Pinger::new()?), None)
    };

    let data = Arc::new(Data {
        store: store::Store::open(store::SERVERS_PATH)?,
        pinger,
        rackline,
        last_report: Mutex::new(None),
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
