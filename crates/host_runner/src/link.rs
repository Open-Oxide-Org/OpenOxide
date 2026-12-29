//! The host's one link to its panel: an `iroh` connection it dials, then serves calls on. When the
//! link drops the host redials with exponential backoff and jitter.

use crate::server;
use crate::service::HostService;
use agent_proto::transport::{HostDialer, PanelSession};
use agent_proto::{EndpointAddr, EndpointId, RelayUrl};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PANEL_ID_ENV: &str = "OPENOXIDE_PANEL_ID";
pub const PANEL_ADDRS_ENV: &str = "OPENOXIDE_PANEL_ADDRS";
pub const PANEL_RELAY_ENV: &str = "OPENOXIDE_PANEL_RELAY";

const DIAL_TIMEOUT: Duration = Duration::from_secs(15);
/// Stays under the panel's 45 s stale cutoff with jitter, so a healthy host is not "recovered" over SSH.
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A link that stayed up this long counts as healthy and resets the backoff.
const HEALTHY_AFTER: Duration = Duration::from_secs(30);

/// Where the panel is, as enrollment or SSH setup wrote it into `agent.env`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelLink {
    pub id: EndpointId,
    /// `host:port` of the panel's UDP socket, resolved at every dial.
    pub addrs: Vec<String>,
    pub relay: Option<RelayUrl>,
}

impl PanelLink {
    /// `None` when no panel is configured.
    pub fn parse(id: &str, addrs: &str, relay: &str) -> Result<Option<Self>, String> {
        let id = id.trim();
        if id.is_empty() {
            return Ok(None);
        }
        let id = id.parse().map_err(|error| format!("{PANEL_ID_ENV}: {error}"))?;
        let addrs = addrs
            .split(',')
            .map(str::trim)
            .filter(|address| !address.is_empty())
            .map(str::to_string)
            .collect();
        let relay = match relay.trim() {
            "" => None,
            url => Some(url.parse().map_err(|error| format!("{PANEL_RELAY_ENV}: {error}"))?),
        };
        Ok(Some(Self { id, addrs, relay }))
    }

    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let value = |key| get(key).unwrap_or_default();
        Self::parse(&value(PANEL_ID_ENV), &value(PANEL_ADDRS_ENV), &value(PANEL_RELAY_ENV))
    }

    async fn address(&self) -> EndpointAddr {
        let mut address = EndpointAddr::new(self.id);
        for name in &self.addrs {
            match tokio::net::lookup_host(name.as_str()).await {
                Ok(found) => {
                    for socket in found {
                        address = address.with_ip_addr(socket);
                    }
                }
                Err(error) => tracing::warn!(%name, %error, "could not resolve the panel address"),
            }
        }
        match &self.relay {
            Some(relay) => address.with_relay_url(relay.clone()),
            None => address,
        }
    }
}

/// Exponential backoff with +-25% jitter: 1s, 2s, 4s ... capped at `max`.
#[derive(Debug, Clone)]
pub struct Backoff {
    base: Duration,
    max: Duration,
    attempt: u32,
    state: u64,
}

impl Backoff {
    pub fn new(base: Duration, max: Duration) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            ^ (u64::from(std::process::id()) << 32);
        Self::with_seed(base, max, seed | 1)
    }

    pub fn with_seed(base: Duration, max: Duration, seed: u64) -> Self {
        Self {
            base,
            max,
            attempt: 0,
            state: seed | 1,
        }
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*: plenty for jitter.
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_delay(&mut self) -> Duration {
        let exp = self.base.saturating_mul(1u32 << self.attempt.min(16)).min(self.max);
        self.attempt = self.attempt.saturating_add(1);
        let factor = 0.75 + (self.rand() % 5001) as f64 / 10_000.0; // 0.75 ..= 1.25
        exp.mul_f64(factor)
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

async fn dial(link: &PanelLink, dialer: &HostDialer, svc: &HostService) -> Result<PanelSession, String> {
    let address = link.address().await;
    tokio::time::timeout(DIAL_TIMEOUT, dialer.dial(address, svc.hello()))
        .await
        .map_err(|_| "dial timed out".to_string())?
        .map_err(|error| error.to_string())
}

/// Serves `svc` over one freshly dialed link until it drops. Returns how long it stayed up.
async fn serve_link(link: &PanelLink, dialer: &HostDialer, svc: Arc<HostService>) -> Result<Duration, String> {
    let session = dial(link, dialer, &svc).await?;
    tracing::info!(panel = %link.id.fmt_short(), "linked to the panel");
    svc.linked();
    let started = Instant::now();
    let connection = session.connection().clone();
    let ended = tokio::select! {
        ended = session.serve_control() => ended,
        () = server::serve(connection.clone(), svc) => agent_proto::transport::TransportError::Connection("closed".into()),
    };
    tracing::info!(%ended, "panel link ended");
    Ok(started.elapsed())
}

/// Redials forever; closes the endpoint when `shutdown` resolves.
pub async fn run(link: PanelLink, dialer: HostDialer, svc: Arc<HostService>, shutdown: impl Future<Output = ()>) {
    let mut backoff = Backoff::new(Duration::from_secs(1), MAX_BACKOFF);
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            res = serve_link(&link, &dialer, svc.clone()) => match res {
                Ok(up) if up >= HEALTHY_AFTER => backoff.reset(),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "could not reach the panel"),
            },
        }
        let delay = backoff.next_delay();
        tracing::info!(?delay, "redialing panel");
        tokio::select! {
            _ = &mut shutdown => break,
            _ = tokio::time::sleep(delay) => {}
        }
    }
    // Tells the panel at once instead of after the idle timeout.
    let _ = tokio::time::timeout(Duration::from_secs(2), dialer.close()).await;
}
