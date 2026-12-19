//! Server list (`servers.json`). All reads and writes go through one mutex,
//! so the status loop and the slash commands can never overwrite each other.

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::sync::Mutex;

pub const SERVERS_PATH: &str = "servers.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub ip: String,
    #[serde(default)]
    pub maintenance: bool,
    #[serde(default)]
    pub not_installed: bool,
    /// True while the owner has been told the server is down.
    #[serde(default)]
    pub alert: bool,
    /// Consecutive failed checks (not persisted).
    #[serde(skip)]
    pub failures: u32,
}

pub struct Store {
    path: PathBuf,
    servers: Mutex<Vec<Server>>,
}

impl Store {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let servers = if path.exists() {
            let raw = std::fs::read_to_string(&path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            if raw.trim().is_empty() {
                Vec::new()
            } else {
                serde_json::from_str(&raw)
                    .with_context(|| format!("invalid JSON in {}", path.display()))?
            }
        } else {
            write_atomic(&path, b"[]")?;
            Vec::new()
        };
        Ok(Self {
            path,
            servers: Mutex::new(servers),
        })
    }

    pub async fn snapshot(&self) -> Vec<Server> {
        self.servers.lock().await.clone()
    }

    pub async fn len(&self) -> usize {
        self.servers.lock().await.len()
    }

    /// Runs `f` on the list under the lock, then saves it to disk.
    pub async fn update<T>(&self, f: impl FnOnce(&mut Vec<Server>) -> Result<T>) -> Result<T> {
        self.modify(|list| f(list).map(|out| (out, true))).await
    }

    /// Like `update`, but `f` says whether the change must be written to disk.
    /// If `f` fails, nothing is changed.
    pub async fn modify<T>(
        &self,
        f: impl FnOnce(&mut Vec<Server>) -> Result<(T, bool)>,
    ) -> Result<T> {
        let mut servers = self.servers.lock().await;
        let mut copy = servers.clone();
        let (out, persist) = f(&mut copy)?;
        if persist {
            write_atomic(&self.path, &serde_json::to_vec_pretty(&copy)?)?;
        }
        *servers = copy;
        Ok(out)
    }

    pub async fn add(&self, name: &str, ip: &str) -> Result<()> {
        self.update(|list| {
            if find(list, name).is_some() {
                bail!("A server named `{name}` already exists.");
            }
            list.push(Server {
                name: name.to_string(),
                ip: ip.to_string(),
                maintenance: false,
                not_installed: false,
                alert: false,
                failures: 0,
            });
            Ok(())
        })
        .await
    }

    pub async fn remove(&self, name: &str) -> Result<Server> {
        self.update(|list| match find(list, name) {
            Some(i) => Ok(list.remove(i)),
            None => bail!("Server `{name}` not found."),
        })
        .await
    }
}

pub fn find(list: &[Server], name: &str) -> Option<usize> {
    list.iter().position(|s| s.name.eq_ignore_ascii_case(name))
}

/// Writes to a temp file then renames it, so a crash never leaves a half-written file.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, data).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_python_format_and_edits() {
        let dir = std::env::temp_dir().join(format!("sdb-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("servers.json");
        std::fs::write(&path, r#"[{"name":"Web","ip":"1.2.3.4","maintenance":false,"not_installed":false,"status":"","last_status_change":0,"alert":true}]"#).unwrap();
        let store = Store::open(&path).unwrap();
        assert!(store.snapshot().await[0].alert);
        assert!(store.add("web", "5.6.7.8").await.is_err());
        store.add("Db", "5.6.7.8").await.unwrap();
        assert_eq!(store.remove("WEB").await.unwrap().ip, "1.2.3.4");
        assert!(store.remove("nope").await.is_err());
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.snapshot().await.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
