//! Changes a host firewall: lease, re-read, simulate, apply, and for an enable, roll back unless
//! a new connection still gets in.

use std::fmt;
use std::time::Duration;

use host_tasks::{FirewallBackendKind, FirewallEdit, OpenRule};
use os::OsCli;
use os::docker::core::types::{GOSSIP_PORT, MANAGER_PORT, OVERLAY_PORT};
use os::exec::CommandExecutor;
use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RuleAction, RuleComment, RuleSource};

use crate::actions::server_leases;
use crate::config::agent::Agent;
use crate::config::servers::Servers;
use crate::models::{ProxyStatus, Server, ServerTransport};
use crate::services::firewall;
use crate::services::firewall::cluster;
use crate::services::firewall::guard::{Change, PortPurpose, Refusal, RequiredPort, Verdict};
use crate::services::firewall::model::{FirewallKind, ModelRule, Removal};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::inspection::Snapshot;
use crate::services::server::{self};

const DEFAULT_AGENT_PORT: u16 = 7443;
const LEASE_SECONDS: i64 = 300;
const ROLLBACK_AFTER: Duration = Duration::from_secs(60);
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Enable { allow_ssh: bool },
    Disable,
    Add(FirewallRuleSpec),
    Remove { fingerprint: String },
}

/// Why nothing on the host was changed.
#[derive(Debug)]
pub enum Refused {
    Busy,
    Unavailable(String),
    ReadOnly(String),
    NoChange(&'static str),
    Invalid(&'static str),
    RulesChanged,
    SshNotAllowed(Vec<u16>),
    SshRestricted(Vec<u16>),
    UnknownRule(String),
    Protected,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("Another operation is running on this server. Try again when it finishes."),
            Self::Unavailable(reason) | Self::ReadOnly(reason) => f.write_str(reason),
            Self::NoChange(reason) | Self::Invalid(reason) => f.write_str(reason),
            Self::Protected => f.write_str(
                "This port is protected (SSH / OpenOxide UDP / Docker Swarm) and cannot be removed or blocked.",
            ),
            Self::RulesChanged => f.write_str("The rules changed since this page read them. Refresh and try again."),
            Self::SshNotAllowed(ports) => write!(f, "This would lock out port {}. Allow it first.", list(ports)),
            Self::SshRestricted(ports) => {
                write!(f, "Port {} would be reachable from some addresses only.", list(ports))
            }
            Self::UnknownRule(rule) => write!(
                f,
                "The panel cannot verify SSH past the rule `{rule}`. Manage this firewall on the host."
            ),
        }
    }
}

fn list(ports: &[u16]) -> String {
    ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
}

/// A change that reached the host, whether or not the host carried it out.
#[derive(Debug)]
pub struct Applied {
    /// What was asked, for the audit log: `allow 443/tcp from any`.
    pub detail: String,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

pub async fn apply(
    server: &Server,
    operation: Operation,
    acknowledged: bool,
) -> laravel::Result<Result<Applied, Refused>> {
    let held = server_leases::holding(server.id, LEASE_SECONDS, run(server, operation, acknowledged)).await?;
    // Even a failed change may have altered the host.
    server::snapshot::invalidate(server.id).await?;
    Ok(held.unwrap_or(Err(Refused::Busy)))
}

enum Step {
    Enable { open: Vec<OpenRule> },
    Disable,
    Add(FirewallRuleSpec),
    Remove(Removal),
}

async fn run(server: &Server, operation: Operation, acknowledged: bool) -> Result<Applied, Refused> {
    let executor = ServerExecutor::new(server)
        .map_err(Refused::Unavailable)?
        .script_executor()
        .await
        .map_err(Refused::Unavailable)?;
    let snapshot = server::inspection::read_firewall(&executor)
        .await
        .map_err(|error| Refused::Unavailable(server::inspection::failure(&error)))?;
    if let Some(reason) = snapshot.read_only_reason() {
        return Err(Refused::ReadOnly(reason));
    }

    let mut warnings = Vec::new();
    let (step, detail) = if operation == Operation::Disable {
        // Turning a firewall off cannot lock anybody out, even on a host whose SSH port is unknown.
        if !snapshot.model.active {
            return Err(Refused::NoChange("The firewall is already disabled."));
        }
        (Step::Disable, "firewall disabled".to_string())
    } else {
        let Protected {
            ports: required,
            unknown_peers,
        } = required_ports(server, &snapshot).await.map_err(Refused::Unavailable)?;
        // A node with no known address would be cut off from the cluster.
        if matches!(operation, Operation::Enable { .. }) && !unknown_peers.is_empty() {
            return Err(Refused::Unavailable(format!(
                "The panel does not know the IP address of these Swarm nodes, so enabling the firewall would cut them off: {}.",
                unknown_peers.join(", ")
            )));
        }
        let (step, changes, detail) = plan(&snapshot, operation, &required)?;
        if firewall::guard::touches_protected(&snapshot.model, &changes, &required) {
            return Err(Refused::Protected);
        }
        match firewall::guard::check(&snapshot.model, &changes, &required) {
            Verdict::Safe { warnings: found } => warnings = found,
            Verdict::Restricted { ports, warnings: found } => {
                // Without an agent, a wrong source address would leave no way back in.
                if !acknowledged || !crate::services::agent::is_live(server) {
                    return Err(Refused::SshRestricted(ports));
                }
                warnings = found;
            }
            Verdict::Refused(Refusal::LocksOut(ports)) => return Err(Refused::SshNotAllowed(ports)),
            Verdict::Refused(Refusal::UnknownRule(rule)) => return Err(Refused::UnknownRule(rule)),
        }
        (step, detail)
    };

    let error = execute(server, &executor, &snapshot, step).await.err();
    Ok(Applied {
        detail,
        warnings,
        error,
    })
}

fn plan(
    snapshot: &Snapshot,
    operation: Operation,
    required: &[RequiredPort],
) -> Result<(Step, Vec<Change>, String), Refused> {
    let model = &snapshot.model;
    match operation {
        Operation::Disable => Ok((Step::Disable, vec![Change::Disable], "firewall disabled".into())),
        Operation::Enable { allow_ssh } => {
            if model.active {
                return Err(Refused::NoChange("The firewall is already enabled."));
            }
            // Protected ports are opened unasked; `allow_ssh` adds the panel's own.
            let open: Vec<OpenRule> = required
                .iter()
                .filter(|need| need.purpose.is_protected() || (allow_ssh && need.purpose.is_essential()))
                // Only what the current rules leave shut.
                .filter(|need| shut(snapshot, need))
                .filter_map(|need| {
                    Some(OpenRule {
                        spec: inbound(need.port, need.protocol, need.source)?,
                        comment: comment(need),
                    })
                })
                .collect();
            let mut changes: Vec<Change> = open.iter().map(|rule| add_change(snapshot, &rule.spec)).collect();
            changes.push(Change::Enable);
            let detail = open.iter().fold("firewall enabled".to_string(), |detail, rule| {
                format!("{detail}, {}", describe(&rule.spec))
            });
            Ok((Step::Enable { open }, changes, detail))
        }
        Operation::Add(spec) => {
            if !spec.is_valid() {
                return Err(Refused::Invalid("A port range needs a protocol."));
            }
            if model.kind == FirewallKind::Firewalld {
                if !model.active {
                    return Err(Refused::ReadOnly("Start firewalld before editing its rules.".into()));
                }
                if spec.protocol.is_none() {
                    return Err(Refused::Invalid("firewalld needs a protocol: TCP or UDP."));
                }
            }
            let detail = describe(&spec);
            Ok((Step::Add(spec), vec![add_change(snapshot, &spec)], detail))
        }
        Operation::Remove { fingerprint } => {
            if model.kind == FirewallKind::Firewalld && !model.active {
                return Err(Refused::ReadOnly("Start firewalld before editing its rules.".into()));
            }
            let removal = snapshot.removal(&fingerprint).ok_or(Refused::RulesChanged)?;
            let (zone, entry) = removal.model_entry();
            let change = Change::Remove {
                zone: zone.to_string(),
                entry,
            };
            let detail = format!("removed {}", describe_removal(&removal));
            Ok((Step::Remove(removal), vec![change], detail))
        }
    }
}

/// Whether the current rules leave this essential port closed once the firewall is on.
fn shut(snapshot: &Snapshot, need: &RequiredPort) -> bool {
    matches!(
        firewall::guard::check(&snapshot.model, &[Change::Enable], &[*need]),
        Verdict::Refused(Refusal::LocksOut(_))
    )
}

fn add_change(snapshot: &Snapshot, spec: &FirewallRuleSpec) -> Change {
    Change::Add {
        zone: snapshot.default_zone.clone(),
        rule: ModelRule::from(spec),
    }
}

pub fn describe(spec: &FirewallRuleSpec) -> String {
    let target = spec.ufw_target().unwrap_or_else(|| "any port".into());
    let source = spec.source.text().unwrap_or_else(|| "any".into());
    format!("{} {target} from {source}", spec.action.as_str())
}

fn describe_removal(removal: &Removal) -> String {
    match removal {
        Removal::Ufw(spec) => describe(spec),
        Removal::Port { zone, port, protocol } => {
            format!("port {}/{} from zone {zone}", port.firewalld(), protocol.as_str())
        }
        Removal::Service { zone, name } => format!("service {name} from zone {zone}"),
        Removal::Rich { zone, rule } => format!("`{}` from zone {zone}", rule.as_str()),
    }
}

/// What the server has to keep reachable.
#[derive(Debug)]
pub struct Protected {
    pub ports: Vec<RequiredPort>,
    /// Swarm nodes no rule can be written for.
    pub unknown_peers: Vec<String>,
}

fn comment(need: &RequiredPort) -> Option<RuleComment> {
    match need.purpose {
        PortPurpose::Ssh => Some(RuleComment::Ssh),
        PortPurpose::AgentLink => Some(RuleComment::AgentLink),
        PortPurpose::Swarm => match need.port {
            MANAGER_PORT => Some(RuleComment::SwarmManagement),
            GOSSIP_PORT => Some(RuleComment::SwarmDiscovery),
            OVERLAY_PORT => Some(RuleComment::SwarmOverlay),
            _ => None,
        },
        PortPurpose::Panel | PortPurpose::Proxy => None,
    }
}

fn need(port: u16, protocol: NetworkProtocol, purpose: PortPurpose) -> RequiredPort {
    RequiredPort {
        port,
        protocol,
        purpose,
        source: RuleSource::Any,
    }
}

/// SSH, the port hosts dial the panel on, and Swarm's ports towards the other nodes of a cluster.
/// A cluster of one talks to itself over loopback and needs none.
pub async fn protected_ports(server: &Server, sshd_ports: &[u16]) -> Result<Protected, String> {
    let mut ssh = sshd_ports.to_vec();
    ssh.extend(u16::try_from(server.port));
    ssh.sort_unstable();
    ssh.dedup();
    let mut ports: Vec<RequiredPort> = ssh
        .into_iter()
        .map(|port| need(port, NetworkProtocol::Tcp, PortPurpose::Ssh))
        .collect();

    let agents = laravel::config()
        .section::<Agent>()
        .iroh_bind
        .as_deref()
        .and_then(|listen| listen.trim().rsplit_once(':')?.1.parse().ok())
        .unwrap_or(DEFAULT_AGENT_PORT);
    ports.push(need(agents, NetworkProtocol::Udp, PortPurpose::AgentLink));

    let peers = cluster::peers(server).await.map_err(|error| error.to_string())?;
    let manager = server.swarm_manager().then_some((MANAGER_PORT, NetworkProtocol::Tcp));
    let swarm = manager.into_iter().chain([
        (GOSSIP_PORT, NetworkProtocol::Tcp),
        (GOSSIP_PORT, NetworkProtocol::Udp),
        (OVERLAY_PORT, NetworkProtocol::Udp),
    ]);
    for (port, protocol) in swarm {
        ports.extend(peers.addresses.iter().map(|&address| RequiredPort {
            source: RuleSource::Cidr(address.into()),
            ..need(port, protocol, PortPurpose::Swarm)
        }));
    }
    Ok(Protected {
        ports,
        unknown_peers: peers.unknown,
    })
}

/// The protected ports, plus what else the server serves.
pub async fn required_ports(server: &Server, snapshot: &Snapshot) -> Result<Protected, String> {
    let server_port = u16::try_from(server.port).map_err(|_| "The server's SSH port is invalid.".to_string())?;
    let listening: Vec<u16> = snapshot.listening_tcp();
    // Refuses a change when nothing shows where SSH listens.
    firewall::guard::ssh_ports(&snapshot.sshd_ports, server_port, &listening)?;
    let mut required = protected_ports(server, &snapshot.sshd_ports).await?;

    let tcp = |port, purpose| need(port, NetworkProtocol::Tcp, purpose);
    if server.is_local == Some(true) {
        let panel = laravel::config().section::<Servers>().panel_port;
        required.ports.push(tcp(panel, PortPurpose::Panel));
    }
    if server.proxy_status == ProxyStatus::Running {
        required
            .ports
            .extend([tcp(80, PortPurpose::Proxy), tcp(443, PortPurpose::Proxy)]);
    }
    Ok(required)
}

async fn execute(server: &Server, executor: &CommandExecutor, snapshot: &Snapshot, step: Step) -> Result<(), String> {
    let link = ServerExecutor::new(server)?;
    let backend = match snapshot.model.kind {
        FirewallKind::Ufw => FirewallBackendKind::Ufw,
        _ => FirewallBackendKind::Firewalld,
    };
    let edit = match step {
        Step::Enable { open } => return enable(server, &link, executor, snapshot, backend, open).await,
        Step::Disable => FirewallEdit::Disable,
        Step::Add(spec) => FirewallEdit::Add {
            spec,
            has_rules: snapshot.has_rules(),
        },
        Step::Remove(Removal::Ufw(spec)) => FirewallEdit::DeleteUfw { spec },
        Step::Remove(Removal::Port { zone, port, protocol }) => FirewallEdit::RemovePort { zone, port, protocol },
        Step::Remove(Removal::Service { zone, name }) => FirewallEdit::RemoveService { zone, name },
        Step::Remove(Removal::Rich { zone, rule }) => FirewallEdit::RemoveRich { zone, rule },
    };
    Host::over(Some(&link), executor)
        .firewall()
        .edit(backend, snapshot.default_zone.clone(), edit)
        .await
        .map_err(String::from)
}

/// The host arms a rollback before turning the firewall on; only a new connection from here
/// disarms it.
async fn enable(
    server: &Server,
    link: &ServerExecutor,
    executor: &CommandExecutor,
    snapshot: &Snapshot,
    backend: FirewallBackendKind,
    open: Vec<OpenRule>,
) -> Result<(), String> {
    Host::over(Some(link), executor)
        .firewall()
        .arm(
            backend,
            snapshot.default_zone.clone(),
            open,
            snapshot.has_rules(),
            ROLLBACK_AFTER.as_secs(),
        )
        .await?;

    verify(server).await.map_err(|reason| {
        format!(
            "A new connection did not get through, so the server turns the firewall off again within {} seconds: {reason}",
            ROLLBACK_AFTER.as_secs()
        )
    })?;

    Host::over(Some(link), executor)
        .firewall()
        .confirm()
        .await
        .map_err(String::from)
}

/// What [`open_port`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum PortOpened {
    Added,
    /// The rule was already there, so it is not this caller's to take away.
    Present,
    /// No firewall the panel manages; nothing was changed.
    Unmanaged(String),
}

fn inbound(port: u16, protocol: NetworkProtocol, source: RuleSource) -> Option<FirewallRuleSpec> {
    Some(FirewallRuleSpec {
        action: RuleAction::Allow,
        port: Some(PortSpec::single(port)?),
        protocol: Some(protocol),
        source,
    })
}

fn allow_rule(snapshot: &Snapshot, spec: FirewallRuleSpec) -> Option<Removal> {
    let removal = match snapshot.model.kind {
        FirewallKind::Ufw => Removal::Ufw(spec),
        _ => Removal::Port {
            zone: snapshot.default_zone.clone(),
            port: spec.port?,
            protocol: spec.protocol?,
        },
    };
    snapshot.removal(&removal.fingerprint())
}

/// Allows inbound traffic to a port. The caller holds the server's lease.
pub async fn open_port(
    server: &Server,
    executor: &CommandExecutor,
    port: u16,
    protocol: NetworkProtocol,
) -> Result<PortOpened, String> {
    let snapshot = server::inspection::read_firewall(executor)
        .await
        .map_err(|error| server::inspection::failure(&error))?;
    if let Some(reason) = snapshot.read_only_reason() {
        return Ok(PortOpened::Unmanaged(reason));
    }
    if snapshot.model.kind == FirewallKind::Firewalld && !snapshot.model.active {
        return Ok(PortOpened::Unmanaged("firewalld is stopped.".into()));
    }
    let spec = inbound(port, protocol, RuleSource::Any).ok_or("Ports start at 1.")?;
    if allow_rule(&snapshot, spec).is_some() {
        return Ok(PortOpened::Present);
    }
    let added = execute(server, executor, &snapshot, Step::Add(spec)).await;
    let _ = server::snapshot::invalidate(server.id).await;
    added.map(|()| PortOpened::Added)
}

/// Takes back a rule [`open_port`] added. The caller holds the server's lease.
pub async fn close_port(
    server: &Server,
    executor: &CommandExecutor,
    port: u16,
    protocol: NetworkProtocol,
) -> Result<(), String> {
    let snapshot = server::inspection::read_firewall(executor)
        .await
        .map_err(|error| server::inspection::failure(&error))?;
    let Some(removal) = inbound(port, protocol, RuleSource::Any).and_then(|spec| allow_rule(&snapshot, spec)) else {
        return Ok(());
    };
    let removed = execute(server, executor, &snapshot, Step::Remove(removal)).await;
    let _ = server::snapshot::invalidate(server.id).await;
    removed
}

/// Connections that already exist survive on connection tracking, so only a new one proves anything.
pub(crate) async fn verify(server: &Server) -> Result<(), String> {
    let connect = async {
        let transport = ServerExecutor::new(server)?;
        let executor = if server.ssh_key_id.is_some() && server.transport != ServerTransport::Agent {
            transport.ssh_command_executor().await?
        } else {
            transport.script_executor().await?
        };
        OsCli::new(&executor)
            .system()
            .kernel()
            .run()
            .await
            .map(drop)
            .map_err(|error| server::inspection::failure(&error))
    };
    tokio::time::timeout(VERIFY_TIMEOUT, connect)
        .await
        .unwrap_or_else(|_| Err("the connection timed out".into()))
}
