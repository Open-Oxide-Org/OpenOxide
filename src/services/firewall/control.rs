//! Changes a host firewall: lease, re-read, simulate, apply, and for an enable, roll back unless
//! a new connection still gets in.

use std::fmt;
use std::time::Duration;

use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RichRule, RuleAction, RuleSource};

use crate::actions::server_leases;
use crate::config::agent::Agent;
use crate::config::servers::Servers;
use crate::models::{ProxyStatus, Server, ServerTransport};
use crate::services::firewall;
use crate::services::firewall::guard::{Change, PortPurpose, Refusal, RequiredPort, Verdict};
use crate::services::firewall::model::{FirewallKind, ModelRule, Removal};
use crate::services::server;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::Snapshot;

const LEASE_SECONDS: i64 = 300;
const ROLLBACK_UNIT: &str = "openoxide-fw-rollback";
const ROLLBACK_TIMER: &str = "openoxide-fw-rollback.timer";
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
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("Another operation is running on this server. Try again when it finishes."),
            Self::Unavailable(reason) | Self::ReadOnly(reason) => f.write_str(reason),
            Self::NoChange(reason) | Self::Invalid(reason) => f.write_str(reason),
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
    Enable { open: Vec<FirewallRuleSpec> },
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
        let required = required_ports(server, &snapshot).map_err(Refused::Unavailable)?;
        let (step, changes, detail) = plan(&snapshot, operation, &required)?;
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
            let open: Vec<FirewallRuleSpec> = if allow_ssh {
                required
                    .iter()
                    .filter(|need| need.purpose.is_essential())
                    .filter_map(|need| {
                        Some(FirewallRuleSpec {
                            action: RuleAction::Allow,
                            port: Some(PortSpec::single(need.port)?),
                            protocol: Some(need.protocol),
                            source: RuleSource::Any,
                        })
                    })
                    // Only what the current rules leave shut.
                    .filter(|spec| shut(snapshot, spec, required))
                    .collect()
            } else {
                Vec::new()
            };
            let mut changes: Vec<Change> = open.iter().map(|spec| add_change(snapshot, spec)).collect();
            changes.push(Change::Enable);
            let detail = open.iter().fold("firewall enabled".to_string(), |detail, spec| {
                format!("{detail}, {}", describe(spec))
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
fn shut(snapshot: &Snapshot, spec: &FirewallRuleSpec, required: &[RequiredPort]) -> bool {
    let need: Vec<RequiredPort> = required
        .iter()
        .filter(|need| Some(need.port) == spec.port.map(|port| port.bounds().0))
        .copied()
        .collect();
    matches!(
        firewall::guard::check(&snapshot.model, &[Change::Enable], &need),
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

pub fn required_ports(server: &Server, snapshot: &Snapshot) -> Result<Vec<RequiredPort>, String> {
    let server_port = u16::try_from(server.port).map_err(|_| "The server's SSH port is invalid.".to_string())?;
    let listening: Vec<u16> = snapshot.listening_tcp();
    let tcp = |port, purpose| RequiredPort {
        port,
        protocol: NetworkProtocol::Tcp,
        purpose,
    };
    let udp = |port, purpose| RequiredPort {
        port,
        protocol: NetworkProtocol::Udp,
        purpose,
    };
    let mut required: Vec<RequiredPort> = firewall::guard::ssh_ports(&snapshot.sshd_ports, server_port, &listening)?
        .into_iter()
        .map(|port| tcp(port, PortPurpose::Ssh))
        .collect();

    // Remote agents dial out; only the panel's own host takes connections for them.
    if server.is_local == Some(true) {
        let panel = laravel::config().section::<Servers>().panel_port;
        required.push(tcp(panel, PortPurpose::Panel));
        let agents = laravel::config()
            .section::<Agent>()
            .iroh_bind
            .as_deref()
            .and_then(|listen| listen.trim().rsplit_once(':')?.1.parse().ok());
        required.extend(agents.map(|port| RequiredPort {
            port,
            protocol: NetworkProtocol::Udp,
            purpose: PortPurpose::AgentLink,
        }));
    }
    if server.proxy_status == ProxyStatus::Running {
        required.extend([tcp(80, PortPurpose::Proxy), tcp(443, PortPurpose::Proxy)]);
    }
    if server.swarm_state.as_deref() == Some("active") {
        required.extend([
            tcp(2377, PortPurpose::Swarm),
            tcp(7946, PortPurpose::Swarm),
            udp(7946, PortPurpose::Swarm),
            udp(4789, PortPurpose::Swarm),
        ]);
    }
    Ok(required)
}

async fn execute(server: &Server, executor: &CommandExecutor, snapshot: &Snapshot, step: Step) -> Result<(), String> {
    let failed = |error: ExecError| server::inspection::failure(&error);
    let os = OsCli::new(executor);
    let ufw = os.firewall().ufw();
    let firewalld = os.firewall().firewalld();
    let zone = snapshot.default_zone.as_str();
    let kind = snapshot.model.kind;

    match step {
        Step::Enable { open } => enable(server, executor, snapshot, &open).await,
        Step::Disable => match kind {
            FirewallKind::Ufw => os.firewall().disable().run().await,
            _ => os.service_api().service("firewalld").disable().now().run().await,
        }
        .map(drop)
        .map_err(failed),
        Step::Add(spec) => {
            if kind == FirewallKind::Ufw {
                let add = ufw.add(spec);
                // ufw has no first position to prepend to in an empty list.
                let add = if snapshot.has_rules() { add.prepend() } else { add };
                return add.run().await.map(drop).map_err(failed);
            }
            let (Some(port), Some(protocol)) = (spec.port, spec.protocol) else {
                return Err("firewalld needs a port and a protocol.".into());
            };
            // Both the running and the saved firewall, without a reload that drops others' rules.
            for permanent in [false, true] {
                let change = if spec.action == RuleAction::Allow && spec.source == RuleSource::Any {
                    firewalld.add_port(zone, port, protocol)
                } else {
                    let rule = RichRule::from_spec(&spec).ok_or("That rule cannot be written for firewalld.")?;
                    firewalld.add_rich(zone, &rule)
                };
                change.permanent(permanent).run().await.map_err(failed)?;
            }
            Ok(())
        }
        Step::Remove(removal) => {
            if let Removal::Ufw(spec) = removal {
                return ufw.delete(spec).run().await.map(drop).map_err(failed);
            }
            for permanent in [false, true] {
                let change = match &removal {
                    Removal::Port { zone, port, protocol } => firewalld.remove_port(zone, *port, *protocol),
                    Removal::Service { zone, name } => firewalld.remove_service(zone, name),
                    Removal::Rich { zone, rule } => firewalld.remove_rich(zone, rule),
                    Removal::Ufw(_) => return Ok(()),
                };
                change.permanent(permanent).run().await.map_err(failed)?;
            }
            Ok(())
        }
    }
}

async fn enable(
    server: &Server,
    executor: &CommandExecutor,
    snapshot: &Snapshot,
    open: &[FirewallRuleSpec],
) -> Result<(), String> {
    let failed = |error: ExecError| server::inspection::failure(&error);
    let os = OsCli::new(executor);
    let is_ufw = snapshot.model.kind == FirewallKind::Ufw;

    let mut has_rules = snapshot.has_rules();
    for spec in open {
        if is_ufw {
            let add = os.firewall().ufw().add(*spec);
            let add = if has_rules { add.prepend() } else { add };
            add.run().await.map_err(failed)?;
            has_rules = true;
        } else if let (Some(port), Some(protocol)) = (spec.port, spec.protocol) {
            os.firewall()
                .firewalld()
                .offline_add_port(&snapshot.default_zone, port, protocol)
                .run()
                .await
                .map_err(failed)?;
        }
    }

    // A timer left by an earlier attempt would keep the new one from being created.
    let _ = os.service_api().service(ROLLBACK_TIMER).stop().run().await;
    let (program, args): (&str, &[&str]) = if is_ufw {
        ("ufw", &["disable"])
    } else {
        ("systemctl", &["disable", "--now", "firewalld"])
    };
    os.service_api()
        .transient(ROLLBACK_UNIT, program)
        .args(args.iter().copied())
        .on_active(ROLLBACK_AFTER)
        .collect()
        .run()
        .await
        .map_err(|error| {
            format!(
                "The firewall was left off: no rollback timer could be set ({})",
                failed(error)
            )
        })?;

    if is_ufw {
        os.firewall().enable().run().await
    } else {
        os.service_api().service("firewalld").enable().now().run().await
    }
    .map_err(failed)?;

    verify(server).await.map_err(|reason| {
        format!(
            "A new connection did not get through, so the server turns the firewall off again within {} seconds: {reason}",
            ROLLBACK_AFTER.as_secs()
        )
    })?;

    os.service_api()
        .service(ROLLBACK_TIMER)
        .stop()
        .run()
        .await
        .map(drop)
        .map_err(|error| {
            format!(
                "The firewall is on, but its rollback timer could not be stopped and will turn it off: {}",
                failed(error)
            )
        })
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

fn inbound(port: u16, protocol: NetworkProtocol) -> Option<FirewallRuleSpec> {
    Some(FirewallRuleSpec {
        action: RuleAction::Allow,
        port: Some(PortSpec::single(port)?),
        protocol: Some(protocol),
        source: RuleSource::Any,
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
    let spec = inbound(port, protocol).ok_or("Ports start at 1.")?;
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
    let Some(removal) = inbound(port, protocol).and_then(|spec| allow_rule(&snapshot, spec)) else {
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
