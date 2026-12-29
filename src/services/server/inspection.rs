//! Read-only looks at a server's host firewall, listening ports and pending package updates.
//! They run typed `os` builders as shell scripts, over the agent or SSH.

use std::time::Duration;

use laravel::prelude::*;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::firewall::{FirewallProbe, FirewalldProbe, probe};
use os::network::listening::{ListeningSocket, SocketProtocol, parse_sockets};
use os::package::{PackageManager, detect_manager, is_security_suite, parse_security};
use serde::{Deserialize, Serialize};

use os::system::sshd;

use crate::models::Server;
use crate::services::firewall::guard::RequiredPort;
use crate::services::firewall::model::{
    Entry, FirewallModel, IncomingPolicy, Removal, RuleKind, Zone, parse_ufw_added, parse_ufw_default, parse_zone,
};
use crate::services::server::executor::{Route, ServerExecutor};
use crate::services::{firewall, server};

pub use crate::services::firewall::model::FirewallKind;

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// What a panel page shows for one inspection: the report, or why the host cannot give it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Inspected<T> {
    Ready { report: T },
    Unavailable { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallRule {
    pub to: String,
    pub action: String,
    pub from: String,
    /// Names the rule for deleting it; absent for rules the panel cannot write again.
    pub fingerprint: Option<String>,
    /// Keeps SSH, the agent link or Swarm open, so the panel will not delete it.
    #[serde(default)]
    pub protected: bool,
}

/// A deletable line of a firewalld zone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZoneRule {
    pub zone: String,
    pub kind: RuleKind,
    /// As the zone listing writes it.
    pub value: String,
    pub fingerprint: String,
    #[serde(default)]
    pub protected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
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
    /// The process holding the socket; absent when the host would not say, and for non-admins.
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub user: Option<String>,
    /// The container or panel service that publishes the port.
    #[serde(default)]
    pub container: Option<PortContainer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortContainer {
    /// The container, or the Swarm service for an ingress port.
    pub name: Option<String>,
    pub service: Option<PortService>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortService {
    pub id: u64,
    pub name: String,
}

impl FirewallReport {
    /// What someone who does not administer the server sees: panel services, but no processes and
    /// no other containers.
    pub fn without_process_owners(mut self) -> Self {
        for socket in &mut self.listening {
            socket.process = None;
            socket.pid = None;
            socket.user = None;
            socket.container = socket.container.take().and_then(|container| {
                Some(PortContainer {
                    name: None,
                    service: Some(container.service?),
                })
            });
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirewallReport {
    pub kind: FirewallKind,
    pub active: bool,
    /// Structured rules, for backends whose output is a table (`ufw`).
    pub rules: Vec<FirewallRule>,
    /// The backend's own output, for backends without a rule table.
    pub lines: Vec<String>,
    pub zone_rules: Vec<ZoneRule>,
    pub listening: Vec<ListeningPort>,
    /// Why the panel only reads this firewall; absent when it can change it.
    pub read_only_reason: Option<String>,
    pub default_incoming: Option<IncomingPolicy>,
    /// The ports `sshd` says it listens on; empty when it did not say.
    pub ssh_ports: Vec<u16>,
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
    /// The suite (apt) or repository (dnf) offering the new version.
    pub repo: Option<String>,
    pub security: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdatesReport {
    pub manager: UpdateManager,
    /// Whether the panel can read this manager's output; `packages` is empty when it cannot.
    pub parsed: bool,
    pub packages: Vec<PendingUpdate>,
    /// Why the panel only reads this host's packages; absent when it can change them.
    pub read_only_reason: Option<String>,
    /// Absent when the host could not say.
    pub reboot_required: Option<bool>,
}

async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

pub async fn firewall(server: &Server) -> Inspected<FirewallReport> {
    match inspect_firewall(server).await {
        Ok(report) => Inspected::Ready { report },
        Err(reason) => Inspected::Unavailable { reason },
    }
}

/// One call where the host can gather it all, else scripts.
async fn inspect_firewall(server: &Server) -> Result<FirewallReport, String> {
    let transport = ServerExecutor::new(server)?;
    let call = transport.typed(async |client| client.read_firewall().await);
    // Asked for beside the firewall rather than after it, to share the round trip.
    let (reading, holders) = tokio::join!(tokio::time::timeout(PROBE_TIMEOUT, call), async {
        match transport.route() {
            Route::Agent => Some(firewall::listening::docker_holders(server).await),
            Route::Ssh => None,
        }
    });
    let reading = reading.map_err(|_| "The server did not answer in time.".to_string())?;

    let Some(reading) = reading else {
        let executor = executor(server).await?;
        let sockets = firewall::listening::typed_sockets(server).await;
        let snapshot = read_firewall_with(&executor, sockets)
            .await
            .map_err(|error| failure(&error))?;
        let protected = firewall::control::protected_ports(server, &snapshot.sshd_ports).await?;
        let mut report = snapshot.report(&protected.ports);
        firewall::listening::resolve_owners(server, &executor, &mut report.listening, holders).await;
        return Ok(report);
    };
    let reading = reading.map_err(|status| status.message().to_owned())?;
    let mut snapshot = Snapshot::from_probe(reading.probe);
    snapshot.listening = reading.sockets.into_iter().map(ListeningPort::from).collect();
    let protected = firewall::control::protected_ports(server, &snapshot.sshd_ports).await?;
    let mut report = snapshot.report(&protected.ports);
    let executor = executor(server).await?;
    firewall::listening::resolve_owners(server, &executor, &mut report.listening, holders).await;
    Ok(report)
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

pub(crate) fn failure(error: &ExecError) -> String {
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
        other => other.to_string(),
    }
}

/// One look at a host's firewall: what the page shows and what a change is simulated against.
pub struct Snapshot {
    pub model: FirewallModel,
    /// Where new firewalld rules go; empty for ufw.
    pub default_zone: String,
    pub sshd_ports: Vec<u16>,
    rules: Vec<FirewallRule>,
    lines: Vec<String>,
    removable: Vec<(String, RuleKind, String, Removal)>,
    listening: Vec<ListeningPort>,
    both_active: bool,
    default_incoming: Option<IncomingPolicy>,
}

impl Snapshot {
    pub fn read_only_reason(&self) -> Option<String> {
        match self.model.kind {
            _ if self.both_active => {
                Some("ufw and firewalld are both running. Turn one of them off on the host.".into())
            }
            FirewallKind::Iptables => Some("The panel does not edit raw iptables rules.".into()),
            FirewallKind::None => Some("This server has no host firewall the panel can manage.".into()),
            FirewallKind::Ufw | FirewallKind::Firewalld => None,
        }
    }

    pub fn has_rules(&self) -> bool {
        !self.rules.is_empty()
    }

    pub fn listening_tcp(&self) -> Vec<u16> {
        self.listening
            .iter()
            .filter(|socket| socket.protocol == PortProtocol::Tcp)
            .map(|socket| socket.port)
            .collect()
    }

    pub fn removal(&self, fingerprint: &str) -> Option<Removal> {
        self.removable
            .iter()
            .map(|(.., removal)| removal)
            .find(|removal| removal.fingerprint() == fingerprint)
            .cloned()
    }

    fn report(&self, protected: &[RequiredPort]) -> FirewallReport {
        let read_only_reason = self.read_only_reason();
        let editable = read_only_reason.is_none();
        FirewallReport {
            kind: self.model.kind,
            active: self.model.active,
            rules: self
                .rules
                .iter()
                .cloned()
                // ufw's rules and the model's entries are read one for one.
                .zip(self.model.zones.iter().flat_map(|zone| &zone.entries))
                .map(|(mut rule, entry)| {
                    rule.protected = firewall::guard::holds_open(&self.model, "", entry, protected);
                    rule.fingerprint = rule.fingerprint.filter(|_| editable);
                    rule
                })
                .collect(),
            lines: self.lines.clone(),
            // A stopped firewalld can be started, but its rules are edited only while it runs.
            zone_rules: self
                .removable
                .iter()
                .filter(|_| editable && self.model.active && self.model.kind == FirewallKind::Firewalld)
                .map(|(zone, kind, value, removal)| ZoneRule {
                    zone: zone.clone(),
                    kind: *kind,
                    value: value.clone(),
                    fingerprint: removal.fingerprint(),
                    protected: removal
                        .model_entry()
                        .1
                        .is_some_and(|entry| firewall::guard::holds_open(&self.model, zone, &entry, protected)),
                })
                .collect(),
            listening: self.listening.clone(),
            read_only_reason,
            default_incoming: self.default_incoming,
            ssh_ports: self.sshd_ports.clone(),
        }
    }
}

pub async fn read_firewall(executor: &CommandExecutor) -> Result<Snapshot, ExecError> {
    read_firewall_with(executor, None).await
}

/// `sockets` are those the host already listed; `None` reads them over `executor`.
async fn read_firewall_with(
    executor: &CommandExecutor,
    sockets: Option<Vec<ListeningPort>>,
) -> Result<Snapshot, ExecError> {
    let listening = async {
        match sockets {
            Some(sockets) => sockets,
            // A host that cannot list sockets still has a firewall worth showing.
            None => OsCli::new(executor)
                .network()
                .listen_ports_with_process()
                .run()
                .await
                .map_or_else(|_| Vec::new(), |output| parse_listening(&output.stdout)),
        }
    };
    let (probed, listening) = tokio::join!(probe(executor), listening);
    let mut snapshot = Snapshot::from_probe(probed?);
    snapshot.listening = listening;
    Ok(snapshot)
}

impl Snapshot {
    /// What the host's answers mean; `listening` is filled by the caller.
    fn from_probe(probe: FirewallProbe) -> Self {
        let ufw_active = probe
            .ufw_status
            .as_deref()
            .is_some_and(|status| status.contains("Status: active"));
        let mut snapshot = Self {
            model: FirewallModel {
                kind: FirewallKind::None,
                active: false,
                zones: Vec::new(),
            },
            default_zone: String::new(),
            sshd_ports: probe.sshd_config.as_deref().map_or_else(Vec::new, sshd::parse_ports),
            rules: Vec::new(),
            lines: Vec::new(),
            removable: Vec::new(),
            listening: Vec::new(),
            both_active: ufw_active && probe.firewalld_active,
            default_incoming: None,
        };
        if let (Some(status), Some(added)) = (&probe.ufw_status, &probe.ufw_added) {
            read_ufw(status, added, &mut snapshot);
        } else if let Some(firewalld) = probe.firewalld {
            read_firewalld(firewalld, probe.firewalld_active, &mut snapshot);
        } else if let Some(listing) = probe.iptables {
            snapshot.model.kind = FirewallKind::Iptables;
            snapshot.model.active = true;
            snapshot.lines = non_empty_lines(&listing);
        }
        snapshot
    }
}

fn read_ufw(status: &str, added: &str, snapshot: &mut Snapshot) {
    let default = parse_ufw_default(status);
    let mut entries = Vec::new();
    for rule in parse_ufw_added(added) {
        let removal = rule.spec.map(Removal::Ufw);
        let from = match &rule.comment {
            Some(comment) => format!("{} # {comment}", rule.from),
            None => rule.from,
        };
        snapshot.rules.push(FirewallRule {
            to: rule.to,
            action: rule.action.as_str().to_uppercase(),
            from,
            fingerprint: removal.as_ref().map(Removal::fingerprint),
            protected: false,
        });
        if let Some(removal) = removal {
            snapshot
                .removable
                .push((String::new(), RuleKind::Port, String::new(), removal));
        }
        entries.push(rule.entry);
    }
    snapshot.model = FirewallModel {
        kind: FirewallKind::Ufw,
        active: status.contains("Status: active"),
        zones: vec![Zone {
            name: String::new(),
            // Unknown while inactive: assume the strictest.
            default: default.unwrap_or(IncomingPolicy::Deny),
            entries: entries.into_iter().collect::<Vec<Entry>>(),
            source_only: false,
        }],
    };
    snapshot.default_incoming = default;
}

fn read_firewalld(probe: FirewalldProbe, running: bool, snapshot: &mut Snapshot) {
    let default_zone = probe.default_zone;
    let mut zones = Vec::new();
    for (name, listing) in probe.zones {
        let parsed = parse_zone(&name, &listing, name == default_zone);
        snapshot.lines.extend(non_empty_lines(&listing));
        snapshot.removable.extend(
            parsed
                .removable
                .into_iter()
                .map(|(kind, value, removal)| (name.clone(), kind, value, removal)),
        );
        zones.push(parsed.zone);
    }

    snapshot.default_incoming = zones.first().map(|zone: &Zone| zone.default);
    snapshot.model = FirewallModel {
        kind: FirewallKind::Firewalld,
        active: running,
        zones,
    };
    snapshot.default_zone = default_zone;
}

async fn inspect_updates(executor: &CommandExecutor) -> Result<UpdatesReport, ExecError> {
    let supported = server::packages::support(executor).await;
    let manager = match supported {
        Ok(manager) => manager,
        Err(_) => detect_manager(executor).await,
    };
    let cli = OsCli::new(executor);
    let changeable = supported.as_ref().ok().copied();
    let (listed, reboot_required, security) = tokio::join!(
        list_upgradable(&cli, manager),
        async {
            match changeable {
                Some(manager) => cli.system().reboot_required(manager).run().await.ok(),
                None => None,
            }
        },
        async {
            match changeable {
                Some(PackageManager::Dnf) => cli.package_api().list_security(PackageManager::Dnf).run().await.ok(),
                _ => None,
            }
        },
    );
    let (parsed, mut packages) = parse_updates(manager.into(), &listed?);

    if let Some(output) = security {
        let security = parse_security(manager, &output.stdout);
        for package in &mut packages {
            package.security = security.contains(&package.name);
        }
    }

    Ok(UpdatesReport {
        manager: manager.into(),
        parsed,
        packages,
        read_only_reason: supported.err(),
        reboot_required,
    })
}

async fn list_upgradable(cli: &OsCli<'_>, manager: PackageManager) -> Result<String, ExecError> {
    match cli.package_api().list_upgradable().manager(manager).run().await {
        Ok(output) => Ok(output.stdout),
        // `pacman -Qu` exits 1 and prints nothing when the system is current.
        Err(ExecError::CommandFailed { code: Some(1), stderr })
            if manager == PackageManager::Pacman && stderr.trim().is_empty() =>
        {
            Ok(String::new())
        }
        Err(error) => Err(error),
    }
}

fn non_empty_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// Sockets in `ss -H -ltnu[p]` output.
pub fn parse_listening(output: &str) -> Vec<ListeningPort> {
    parse_sockets(output).into_iter().map(ListeningPort::from).collect()
}

impl From<ListeningSocket> for ListeningPort {
    fn from(socket: ListeningSocket) -> Self {
        Self {
            protocol: match socket.protocol {
                SocketProtocol::Tcp => PortProtocol::Tcp,
                SocketProtocol::Udp => PortProtocol::Udp,
            },
            address: socket.address,
            port: socket.port,
            process: socket.process,
            pid: socket.pid,
            user: socket.user,
            container: None,
        }
    }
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
        security: is_security_suite(head.split_once('/').map_or("", |(_, suites)| suites)),
        repo: head.split_once('/').map(|(_, suites)| suites.to_string()),
    })
}

/// `bash.x86_64    5.2.26-3.fc40    updates`
fn parse_rpm(line: &str) -> Option<PendingUpdate> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [name, version, repo] = fields.as_slice() else {
        return None;
    };
    let name = name.rsplit_once('.').map_or(*name, |(name, _arch)| name);
    version.chars().next().filter(char::is_ascii_digit)?;
    Some(PendingUpdate {
        name: name.into(),
        current: None,
        available: (*version).into(),
        repo: Some((*repo).into()),
        security: false,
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
        repo: None,
        security: false,
    })
}

/// `v | repo-update | kernel-default | 6.4.0-1 | 6.4.0-2 | x86_64`
fn parse_zypper(line: &str) -> Option<PendingUpdate> {
    let fields: Vec<&str> = line.split('|').map(str::trim).collect();
    let [status, repo, name, current, available, _arch] = fields.as_slice() else {
        return None;
    };
    (*status == "v").then(|| PendingUpdate {
        name: (*name).into(),
        current: Some((*current).into()),
        available: (*available).into(),
        repo: Some((*repo).into()),
        security: false,
    })
}
