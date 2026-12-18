//! ICMP ping. Uses an unprivileged ICMP socket when the system allows it
//! (net.ipv4.ping_group_range), otherwise a raw socket (root or CAP_NET_RAW).

use anyhow::{anyhow, Context as _, Result};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;
use surge_ping::{Client, Config, PingIdentifier, PingSequence, ICMP};

const TIMEOUT: Duration = Duration::from_secs(2);
const ATTEMPTS: u16 = 3;

pub struct Pinger {
    v4: Client,
    v6: Option<Client>,
    next_ident: AtomicU16,
}

impl Pinger {
    pub fn new() -> Result<Self> {
        let v4 = Client::new(&Config::default()).context(
            "cannot open an ICMP socket: run as root, give the binary CAP_NET_RAW, \
             or allow unprivileged ping (sysctl net.ipv4.ping_group_range)",
        )?;
        let v6 = Client::new(&Config::builder().kind(ICMP::V6).build()).ok();
        Ok(Self {
            v4,
            v6,
            next_ident: AtomicU16::new(std::process::id() as u16),
        })
    }

    /// Returns the round-trip time, or an error if the host did not answer.
    pub async fn ping(&self, host: &str) -> Result<Duration> {
        let addr = resolve(host).await?;
        let client = match addr {
            IpAddr::V4(_) => &self.v4,
            IpAddr::V6(_) => self
                .v6
                .as_ref()
                .ok_or_else(|| anyhow!("IPv6 is not available"))?,
        };
        let ident = PingIdentifier(self.next_ident.fetch_add(1, Ordering::Relaxed));
        let mut pinger = client.pinger(addr, ident).await;
        pinger.timeout(TIMEOUT);
        let mut last_err = None;
        for seq in 0..ATTEMPTS {
            match pinger.ping(PingSequence(seq), &[0; 32]).await {
                Ok((_, rtt)) => return Ok(rtt),
                Err(e) => last_err = Some(e),
            }
        }
        Err(anyhow!(
            "no answer from {host}: {}",
            last_err.map(|e| e.to_string()).unwrap_or_default()
        ))
    }
}

async fn resolve(host: &str) -> Result<IpAddr> {
    if let Ok(ip) = host.parse() {
        return Ok(ip);
    }
    tokio::net::lookup_host((host, 0))
        .await
        .with_context(|| format!("cannot resolve {host}"))?
        .next()
        .map(|a| a.ip())
        .ok_or_else(|| anyhow!("no address for {host}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pings_localhost() {
        let Ok(p) = Pinger::new() else { return }; // no ICMP permission on this machine
        assert!(p.ping("127.0.0.1").await.is_ok());
        assert!(p.ping("localhost").await.is_ok());
    }
}
