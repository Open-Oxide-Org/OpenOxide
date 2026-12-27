//! Read-only looks at a server's Fail2Ban, over the agent or SSH.

use std::net::IpAddr;
use std::time::Duration;

use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::fail2ban::{
    FAIL2BAN_CLIENT, JailName, JailProperty, JailSnapshot, LogSource, parse_actions, parse_ignore_list,
    parse_jail_list, parse_jail_snapshots, parse_jail_status, parse_version,
};
use os::package::{PackageManager, detect_manager};
use serde::{Deserialize, Serialize};

use crate::config::agent::Agent;
use crate::config::servers::Servers;
use crate::models::Server;
use crate::services::fail2ban::guard;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::{self, Inspected};
use crate::services::urls::host_of;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Missing,
    Stopped,
    Running,
}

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
    let executor = match executor(server).await {
        Ok(executor) => executor,
        Err(reason) => return Inspected::Unavailable { reason },
    };
    match read(&executor).await {
        Ok(report) => Inspected::Ready { report },
        Err(error) => Inspected::Unavailable {
            reason: inspection::failure(&error),
        },
    }
}

pub async fn service_state(executor: &CommandExecutor) -> Result<ServiceState, ExecError> {
    let cli = OsCli::new(executor);
    if cli.has_command(FAIL2BAN_CLIENT).run().await.is_err() {
        return Ok(ServiceState::Missing);
    }
    match cli.fail2ban().ping().run().await {
        Ok(_) => Ok(ServiceState::Running),
        // A socket that cannot be opened for lack of rights says nothing about the service.
        Err(ExecError::CommandFailed { stderr, .. }) if !stderr.contains("Permission denied") => {
            Ok(ServiceState::Stopped)
        }
        Err(error) => Err(error),
    }
}

/// The live jails; only meaningful while the service runs.
pub async fn jail_names(executor: &CommandExecutor) -> Result<Vec<JailName>, ExecError> {
    let output = OsCli::new(executor).fail2ban().status().run().await?.stdout;
    parse_jail_list(&output).ok_or_else(|| unreadable("status"))
}

pub fn unreadable(command: &str) -> ExecError {
    ExecError::CommandFailed {
        code: None,
        stderr: format!("The panel could not read `{FAIL2BAN_CLIENT} {command}` on this host."),
    }
}

async fn read(executor: &CommandExecutor) -> Result<HostReport, ExecError> {
    let fail2ban = OsCli::new(executor).fail2ban();
    // Asked together; the answers only count once the service state says they can.
    let (service, version, names) =
        tokio::join!(service_state(executor), fail2ban.version().run(), jail_names(executor),);
    let service = service?;
    let mut report = HostReport {
        service,
        version: None,
        installable: false,
        jails: Vec::new(),
    };
    if service == ServiceState::Missing {
        report.installable = matches!(
            detect_manager(executor).await,
            PackageManager::Apt | PackageManager::Dnf
        );
        return Ok(report);
    }

    report.version = parse_version(&version?.stdout);
    if service == ServiceState::Running {
        let names = names?;
        if !names.is_empty() {
            let output = fail2ban.snapshot_of(&names).execute(executor).await?.stdout;
            report.jails = parse_jail_snapshots(&output).into_iter().map(Jail::from).collect();
            if report.jails.len() != names.len() {
                return Err(unreadable("status <jail>"));
            }
        }
    }
    Ok(report)
}

pub async fn jail_detail(executor: &CommandExecutor, name: JailName) -> Result<JailDetail, ExecError> {
    let jail = OsCli::new(executor).fail2ban().jail(name.clone());
    let status = jail.status().run().await?.stdout;
    let status = parse_jail_status(&status).ok_or_else(|| unreadable("status <jail>"))?;
    let number = |output: String| output.trim().parse::<i64>().ok();
    Ok(JailDetail {
        name: name.to_string(),
        bantime: number(jail.get(JailProperty::BanTime).run().await?.stdout),
        findtime: number(jail.get(JailProperty::FindTime).run().await?.stdout),
        maxretry: number(jail.get(JailProperty::MaxRetry).run().await?.stdout),
        ignored: parse_ignore_list(&jail.get(JailProperty::IgnoreIp).run().await?.stdout),
        actions: parse_actions(&jail.get(JailProperty::Actions).run().await?.stdout),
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
