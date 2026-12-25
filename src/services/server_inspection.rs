//! Read-only looks at a server's host firewall, listening ports and pending package updates.
//! They run typed `os` builders over SSH: the gRPC host only allows deployment programs.

use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::firewall::FirewallBackend;
use os::package::{PackageManager, detect_manager};
use serde::{Deserialize, Serialize};

use crate::models::Server;
use crate::services::server_executor::ServerExecutor;

/// What a panel page shows for one inspection: the report, or why the host cannot give it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Inspected<T> {
    Ready { report: T },
    Unavailable { reason: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallKind {
    Ufw,
    Firewalld,
    Iptables,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallRule {
    pub to: String,
    pub action: String,
    pub from: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortProtocol {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListeningPort {
    pub protocol: PortProtocol,
    pub address: String,
    pub port: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirewallReport {
    pub kind: FirewallKind,
    pub active: bool,
    /// Structured rules, for backends whose output is a table (`ufw`).
    pub rules: Vec<FirewallRule>,
    /// The backend's own output, for backends without a rule table.
    pub lines: Vec<String>,
    pub listening: Vec<ListeningPort>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateManager {
    Apt,
    Dnf,
    Yum,
    Apk,
    Pacman,
    Zypper,
    Xbps,
    Emerge,
    Nix,
    Brew,
}

impl From<PackageManager> for UpdateManager {
    fn from(manager: PackageManager) -> Self {
        match manager {
            PackageManager::Apt => Self::Apt,
            PackageManager::Dnf => Self::Dnf,
            PackageManager::Yum => Self::Yum,
            PackageManager::Apk => Self::Apk,
            PackageManager::Pacman => Self::Pacman,
            PackageManager::Zypper => Self::Zypper,
            PackageManager::Xbps => Self::Xbps,
            PackageManager::Emerge => Self::Emerge,
            PackageManager::Nix => Self::Nix,
            PackageManager::Brew => Self::Brew,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpdate {
    pub name: String,
    pub current: Option<String>,
    pub available: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdatesReport {
    pub manager: UpdateManager,
    /// Whether the panel can read this manager's output; `packages` is empty when it cannot.
    pub parsed: bool,
    pub packages: Vec<PendingUpdate>,
}

async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

pub async fn firewall(server: &Server) -> Inspected<FirewallReport> {
    let executor = match executor(server).await {
        Ok(executor) => executor,
        Err(reason) => return Inspected::Unavailable { reason },
    };
    match inspect_firewall(&executor).await {
        Ok(report) => Inspected::Ready { report },
        Err(error) => Inspected::Unavailable {
            reason: failure(&error),
        },
    }
}

pub async fn updates(server: &Server) -> Inspected<UpdatesReport> {
    let executor = match executor(server).await {
        Ok(executor) => executor,
        Err(reason) => return Inspected::Unavailable { reason },
    };
    match inspect_updates(&executor).await {
        Ok(report) => Inspected::Ready { report },
        Err(error) => Inspected::Unavailable {
            reason: failure(&error),
        },
    }
}

fn failure(error: &ExecError) -> String {
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
        other => other.to_string(),
    }
}

async fn inspect_firewall(executor: &CommandExecutor) -> Result<FirewallReport, ExecError> {
    let cli = OsCli::new(executor);
    let kind = if cli.has_command("ufw").run().await.is_ok() {
        FirewallKind::Ufw
    } else if cli.has_command("firewall-cmd").run().await.is_ok() {
        FirewallKind::Firewalld
    } else if cli.has_command("iptables").run().await.is_ok() {
        FirewallKind::Iptables
    } else {
        FirewallKind::None
    };

    let backend = match kind {
        FirewallKind::Ufw => Some(FirewallBackend::Ufw),
        FirewallKind::Firewalld => Some(FirewallBackend::Firewalld),
        FirewallKind::Iptables => Some(FirewallBackend::Iptables),
        FirewallKind::None => None,
    };
    let output = match backend {
        Some(backend) => Some(cli.firewall().inspect(backend).run().await?.stdout),
        None => None,
    };
    // A host that cannot list sockets still has a firewall worth showing.
    let listening = match cli.network().listen_ports_detailed().run().await {
        Ok(output) => parse_listening(&output.stdout),
        Err(_) => Vec::new(),
    };

    let text = output.unwrap_or_default();
    let (active, rules, lines) = match kind {
        FirewallKind::Ufw => (text.contains("Status: active"), parse_ufw(&text), Vec::new()),
        FirewallKind::Firewalld | FirewallKind::Iptables => (true, Vec::new(), non_empty_lines(&text)),
        FirewallKind::None => (false, Vec::new(), Vec::new()),
    };

    Ok(FirewallReport {
        kind,
        active,
        rules,
        lines,
        listening,
    })
}

async fn inspect_updates(executor: &CommandExecutor) -> Result<UpdatesReport, ExecError> {
    let manager = detect_manager(executor).await;
    let output = match OsCli::new(executor)
        .package_api()
        .list_upgradable()
        .manager(manager)
        .run()
        .await
    {
        Ok(output) => output.stdout,
        // `pacman -Qu` exits 1 and prints nothing when the system is current.
        Err(ExecError::CommandFailed { code: Some(1), stderr })
            if manager == PackageManager::Pacman && stderr.trim().is_empty() =>
        {
            String::new()
        }
        Err(error) => return Err(error),
    };
    let (parsed, packages) = parse_updates(manager.into(), &output);

    Ok(UpdatesReport {
        manager: manager.into(),
        parsed,
        packages,
    })
}

fn non_empty_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// The rule table of `ufw status verbose`: the lines under the `--` ruler.
pub fn parse_ufw(output: &str) -> Vec<FirewallRule> {
    let mut lines = output.lines().skip_while(|line| !line.starts_with("--"));
    lines.next();
    lines
        .filter_map(|line| {
            let columns: Vec<&str> = line
                .split("  ")
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect();
            match columns.as_slice() {
                [to, action, from] => Some(FirewallRule {
                    to: (*to).into(),
                    action: (*action).into(),
                    from: (*from).into(),
                }),
                _ => None,
            }
        })
        .collect()
}

/// Sockets in `ss -H -ltnu` output (`Netid State Recv-Q Send-Q Local:Port Peer:Port`).
pub fn parse_listening(output: &str) -> Vec<ListeningPort> {
    let mut ports: Vec<ListeningPort> = output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let protocol = match fields.next()? {
                "tcp" => PortProtocol::Tcp,
                "udp" => PortProtocol::Udp,
                _ => return None,
            };
            let local = fields.nth(3)?;
            let (address, port) = local.rsplit_once(':')?;
            Some(ListeningPort {
                protocol,
                address: address.trim_matches(['[', ']']).to_string(),
                port: port.parse().ok()?,
            })
        })
        .collect();
    ports.sort_by(|a, b| (a.port, a.protocol as u8, &a.address).cmp(&(b.port, b.protocol as u8, &b.address)));
    ports.dedup();
    ports
}

/// Pending updates in the manager's own list output; `false` when the format is not understood.
pub fn parse_updates(manager: UpdateManager, output: &str) -> (bool, Vec<PendingUpdate>) {
    let packages = match manager {
        UpdateManager::Apt => output.lines().filter_map(parse_apt).collect(),
        UpdateManager::Dnf | UpdateManager::Yum => output.lines().filter_map(parse_rpm).collect(),
        UpdateManager::Pacman => output.lines().filter_map(parse_pacman).collect(),
        UpdateManager::Zypper => output.lines().filter_map(parse_zypper).collect(),
        _ => return (false, Vec::new()),
    };
    (true, packages)
}

/// `openssl/jammy-updates 3.0.2-0ubuntu1.18 amd64 [upgradable from: 3.0.2-0ubuntu1.12]`
fn parse_apt(line: &str) -> Option<PendingUpdate> {
    let (head, rest) = line.split_once(' ')?;
    let name = head
        .split('/')
        .next()
        .filter(|name| head.contains('/') && !name.is_empty())?;
    let available = rest.split_whitespace().next()?;
    let current = rest
        .split_once("upgradable from: ")
        .map(|(_, current)| current.trim_end_matches(']').trim().to_string());
    Some(PendingUpdate {
        name: name.into(),
        current,
        available: available.into(),
    })
}

/// `bash.x86_64    5.2.26-3.fc40    updates`
fn parse_rpm(line: &str) -> Option<PendingUpdate> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [name, version, _repo] = fields.as_slice() else {
        return None;
    };
    let name = name.rsplit_once('.').map_or(*name, |(name, _arch)| name);
    version.chars().next().filter(char::is_ascii_digit)?;
    Some(PendingUpdate {
        name: name.into(),
        current: None,
        available: (*version).into(),
    })
}

/// `linux 6.9.1-1 -> 6.9.2-1`
fn parse_pacman(line: &str) -> Option<PendingUpdate> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [name, current, "->", available] = fields.as_slice() else {
        return None;
    };
    Some(PendingUpdate {
        name: (*name).into(),
        current: Some((*current).into()),
        available: (*available).into(),
    })
}

/// `v | repo-update | kernel-default | 6.4.0-1 | 6.4.0-2 | x86_64`
fn parse_zypper(line: &str) -> Option<PendingUpdate> {
    let fields: Vec<&str> = line.split('|').map(str::trim).collect();
    let [status, _repo, name, current, available, _arch] = fields.as_slice() else {
        return None;
    };
    (*status == "v").then(|| PendingUpdate {
        name: (*name).into(),
        current: Some((*current).into()),
        available: (*available).into(),
    })
}
