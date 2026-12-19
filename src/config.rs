//! Bot configuration (`config.json`), kept compatible with the Python version.

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_PATH: &str = "config.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Emojis {
    pub on: String,
    pub idle: String,
    pub off: String,
    pub not_here: String,
}

impl Default for Emojis {
    fn default() -> Self {
        Self {
            on: "<:on:1118875860854915152> ``Online``".into(),
            idle: "<:idle:1118875857512038560> ``Idle``".into(),
            off: "<:off:1118875858841649183> ``Offline``".into(),
            not_here: "<:no:1121213438505517197> ``Not Here``".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    #[serde(rename = "TOKEN")]
    pub token: String,
    #[serde(rename = "CHAN_ID")]
    pub chan_id: u64,
    #[serde(rename = "MSG_ID")]
    pub msg_id: Option<u64>,
    #[serde(rename = "YOUR_ID")]
    pub your_id: u64,
    /// Seconds between two status refreshes.
    pub sec_loop: u64,
    /// Kept for compatibility with the old config file (answers are now ephemeral).
    #[serde(default = "default_del_time")]
    pub del_time: u64,
    /// Number of consecutive failed checks before a server is shown offline
    /// and the owner is alerted. Avoids alerts on a single lost packet.
    #[serde(default = "default_fail_threshold")]
    pub fail_threshold: u32,
    #[serde(default)]
    pub emojis: Emojis,
    /// RackLine mode: when `rackline.url` is set, the panel is built from the
    /// RackLine status API instead of the bot's own pings.
    #[serde(default)]
    pub rackline: RacklineConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RacklineConfig {
    /// Address of `rl status --serve`, e.g. `http://127.0.0.1:8484` or
    /// `https://status.example.com`. Empty: RackLine mode is off.
    #[serde(default)]
    pub url: String,
    /// Public address of the status page, for the button under the panel.
    /// Empty: `url` when it is https, otherwise no button.
    #[serde(default)]
    pub page_url: String,
    /// Seconds between two reads of the API (minimum 5). The panel is only
    /// edited when RackLine has produced a new report.
    #[serde(default = "default_poll_s")]
    pub poll_s: u64,
}

fn default_poll_s() -> u64 {
    10
}

impl Default for RacklineConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            page_url: String::new(),
            poll_s: default_poll_s(),
        }
    }
}

impl RacklineConfig {
    pub fn enabled(&self) -> bool {
        !self.url.trim().is_empty()
    }

    /// Link for the panel title and button.
    pub fn page(&self) -> Option<String> {
        let page = self.page_url.trim();
        let url = self.url.trim();
        if page.starts_with("http://") || page.starts_with("https://") {
            Some(page.to_string())
        } else if url.starts_with("https://") {
            Some(url.trim_end_matches('/').to_string())
        } else {
            None
        }
    }
}

fn default_del_time() -> u64 {
    3
}
fn default_fail_threshold() -> u32 {
    2
}

impl Default for Config {
    fn default() -> Self {
        Self {
            token: "your_bot_token".into(),
            chan_id: 1234567890,
            msg_id: None,
            your_id: 1234567890,
            sec_loop: 60,
            del_time: default_del_time(),
            fail_threshold: default_fail_threshold(),
            emojis: Emojis::default(),
            rackline: RacklineConfig::default(),
        }
    }
}

pub enum LoadOutcome {
    Ready(Box<Config>),
    /// A template was written; the user must edit it.
    Created(PathBuf),
    /// The file still holds the template values.
    NotConfigured,
}

impl Config {
    pub fn load(path: &Path) -> Result<LoadOutcome> {
        if !path.exists() {
            Config::default().save(path)?;
            return Ok(LoadOutcome::Created(path.to_path_buf()));
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let cfg: Config = serde_json::from_str(&raw)
            .with_context(|| format!("invalid JSON in {}", path.display()))?;
        let template = Config::default();
        if cfg.token == template.token
            || cfg.chan_id == template.chan_id
            || cfg.your_id == template.your_id
        {
            return Ok(LoadOutcome::NotConfigured);
        }
        Ok(LoadOutcome::Ready(Box::new(cfg)))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::store::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}
