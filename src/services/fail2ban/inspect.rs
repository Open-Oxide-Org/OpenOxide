//! Read-only looks at a server's Fail2Ban, over the agent or SSH.

use std::net::IpAddr;
use std::time::Duration;

pub use host_tasks::ServiceState;
use host_tasks::fail2ban_unreadable;
use os::exec::CommandExecutor;
use os::fail2ban::{
    JailName, JailSnapshot, LogSource, parse_actions, parse_ignore_list, parse_jail_snapshots, parse_jail_status,
    parse_version,
};
use serde::{Deserialize, Serialize};

use crate::config::agent::Agent;
use crate::config::servers::Servers;
use crate::models::Server;
use crate::services::fail2ban::guard;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::inspection::{self, Inspected};
use crate::services::urls::host_of;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Files,
    Journal,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    pub detail: String,
}

impl From<LogSource> for Source {
    fn from(source: LogSource) -> Self {
        let (kind, detail) = match source {
            LogSource::Files(files) => (SourceKind::Files, files),
            LogSource::Journal(matches) => (SourceKind::Journal, matches),
            LogSource::Unknown => (SourceKind::Unknown, String::new()),
        };
        Self { kind, detail }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ban {
    pub ip: String,
    /// Host time; absent for a permanent ban, or when the host did not say.
    pub until: Option<String>,
    pub permanent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jail {
    pub name: String,
    pub currently_failed: u64,
    pub total_failed: u64,
    pub currently_banned: u64,
    pub total_banned: u64,
    pub source: Source,
    pub ignored: Vec<String>,
    pub banned: Vec<Ban>,
}

impl From<JailSnapshot> for Jail {
    fn from(snapshot: JailSnapshot) -> Self {
        let JailSnapshot {
            name,
            status,
            ignored,
            expiries,
        } = snapshot;
        let banned = status
            .banned
            .into_iter()
            .map(|ip| {
                let expiry = expiries.iter().find(|expiry| expiry.ip == ip);
                Ban {
                    until: expiry.and_then(|expiry| expiry.until.clone()),
                    permanent: expiry.is_some_and(|expiry| expiry.until.is_none()),
                    ip,
                }
            })
            .collect();
        Self {
            name: name.to_string(),
            currently_failed: status.currently_failed,
            total_failed: status.total_failed,
            currently_banned: status.currently_banned,
            total_banned: status.total_banned,
            source: status.source.into(),
            ignored,
            banned,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostReport {
    pub service: ServiceState,
    pub version: Option<String>,
    /// Whether the panel's package run can install it here.
    pub installable: bool,
    pub jails: Vec<Jail>,
}

#[derive(Debug, Serialize)]
pub struct JailDetail {
    pub name: String,
    /// Seconds; negative is permanent.
    pub bantime: Option<i64>,
    pub findtime: Option<i64>,
    pub maxretry: Option<i64>,
    pub ignored: Vec<String>,
    pub actions: Vec<String>,
    pub source: Source,
}

pub async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub host: HostReport,
    pub panel_ips: Vec<IpAddr>,
}

/// The host's report with the panel's own addresses, which take DNS lookups to find.
pub async fn look(server: &Server) -> Inspected<Look> {
    let (inspected, panel_ips) = tokio::join!(report(server), panel_addresses());
    match inspected {
        Inspected::Ready { report } => Inspected::Ready {
            report: Look {
                host: report,
                panel_ips,
            },
        },
        Inspected::Unavailable { reason } => Inspected::Unavailable { reason },
    }
}

pub async fn report(server: &Server) -> Inspected<HostReport> {
    let found = async {
        let link = ServerExecutor::new(server)?;
        let executor = link.script_executor().await?;
        read(&link, &executor).await
    };
    match found.await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }
}

/// The host's side of [`look`]: one task on a linked host, the same commands from here otherwise.
async fn read(link: &ServerExecutor, executor: &CommandExecutor) -> Result<HostReport, String> {
    let found = Host::over(Some(link), executor).fail2ban().inspect().await?;
    let jails: Vec<Jail> = parse_jail_snapshots(&found.snapshot)
        .into_iter()
        .map(Jail::from)
        .collect();
    if jails.len() != found.jails {
        return Err(inspection::failure(&fail2ban_unreadable("status <jail>")));
    }
    Ok(HostReport {
        service: found.service,
        version: found.version.as_deref().and_then(parse_version),
        installable: found.installable,
        jails,
    })
}

pub async fn jail_detail(server: &Server, name: JailName) -> Result<JailDetail, String> {
    let link = ServerExecutor::new(server)?;
    let executor = link.script_executor().await?;
    let found = Host::over(Some(&link), &executor)
        .fail2ban()
        .inspect_jail(name.to_string())
        .await?;
    let status =
        parse_jail_status(&found.status).ok_or_else(|| inspection::failure(&fail2ban_unreadable("status <jail>")))?;
    let number = |output: &str| output.trim().parse::<i64>().ok();
    Ok(JailDetail {
        name: name.to_string(),
        bantime: number(&found.bantime),
        findtime: number(&found.findtime),
        maxretry: number(&found.maxretry),
        ignored: parse_ignore_list(&found.ignored),
        actions: parse_actions(&found.actions),
        source: status.source.into(),
    })
}

/// Every address a host name or literal stands for; empty when it does not resolve in time.
pub async fn resolve(host: &str) -> Vec<IpAddr> {
    if let Some(ip) = guard::parse_ip(host) {
        return vec![ip];
    }
    match tokio::time::timeout(LOOKUP_TIMEOUT, tokio::net::lookup_host((host, 0))).await {
        Ok(Ok(addresses)) => addresses.map(|address| address.ip().to_canonical()).collect(),
        _ => Vec::new(),
    }
}

/// The addresses a server could see the panel at: `OPENOXIDE_PUBLIC_IP`, and whatever
/// `OPENOXIDE_PUBLIC_URL` and `APP_URL` resolve to.
pub async fn panel_addresses() -> Vec<IpAddr> {
    let config = laravel::config();
    let explicit = config.section::<Servers>().public_ip.clone();
    let public_url = config.section::<Agent>().public_url.clone();
    let app_url = config.app.url.clone();
    let hosts = explicit.into_iter().chain(
        [public_url, Some(app_url)]
            .into_iter()
            .flatten()
            .filter_map(|url| host_of(&url)),
    );

    let mut addresses = Vec::new();
    for host in hosts {
        addresses.extend(resolve(&host).await);
    }
    addresses.retain(|ip| !guard::is_unroutable(*ip));
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}
