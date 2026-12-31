//! Changes a host firewall: lease, re-read, simulate, apply, and for an enable, roll back unless
//! a new connection still gets in.

use std::fmt;
use std::time::Duration;

use host_tasks::{
    FirewallBackendKind, FirewallChange, FirewallChangeOutcome, FirewallContext, FirewallEdit, FirewallRefusal,
    describe_rule, inbound, removal_edit,
};
use os::OsCli;
use os::exec::CommandExecutor;
use os::firewall::{FirewallRuleSpec, NetworkProtocol, RuleSource};

use crate::actions::server_leases;
use crate::config::agent::Agent;
use crate::config::servers::Servers;
use crate::models::{ProxyStatus, Server, ServerTransport};
use crate::services::firewall::cluster;
use crate::services::firewall::guard::RequiredPort;
use crate::services::firewall::model::{FirewallKind, Removal};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::inspection::Snapshot;
use crate::services::server::tasks::HostCallError;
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
    NoChange(String),
    Invalid(String),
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

async fn run(server: &Server, operation: Operation, acknowledged: bool) -> Result<Applied, Refused> {
    let link = ServerExecutor::new(server).map_err(Refused::Unavailable)?;
    let executor = link.script_executor().await.map_err(Refused::Unavailable)?;
    // Turning a firewall off needs no ports kept open, so nothing is looked up for it.
    let context = match operation {
        Operation::Disable => None,
        _ => Some(context(server).await.map_err(Refused::Unavailable)?),
    };
    // Without an agent, a wrong source address would leave no way back in.
    let allow_restricted = acknowledged && crate::services::agent::is_live(server);
    let (change, asked) = match operation {
        Operation::Enable { allow_ssh } => (FirewallChange::Enable { allow_ssh }, "firewall enabled".to_string()),
        Operation::Disable => (FirewallChange::Disable, "firewall disabled".to_string()),
        Operation::Add(spec) => (FirewallChange::Add { spec }, describe(&spec)),
        Operation::Remove { fingerprint } => (FirewallChange::Remove { fingerprint }, "removed a rule".to_string()),
    };

    let outcome = Host::over(Some(&link), &executor)
        .firewall()
        .change(change, context, allow_restricted, ROLLBACK_AFTER.as_secs())
        .await;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        // The task failing is its reading failing: a change that did not take is in the outcome.
        Err(HostCallError::Failed(reason) | HostCallError::Unreachable(reason)) => {
            return Err(Refused::Unavailable(reason));
        }
        // The host may have been told, so it is recorded.
        Err(error) => {
            return Ok(Applied {
                detail: asked,
                warnings: Vec::new(),
                error: Some(error.to_string()),
            });
        }
    };
    match outcome {
        FirewallChangeOutcome::Refused { refusal } => Err(refusal.into()),
        FirewallChangeOutcome::Applied {
            detail,
            warnings,
            mut error,
            armed,
        } => {
            if armed {
                error = keep_on(server, &link, &executor).await.err();
            }
            Ok(Applied {
                detail,
                warnings,
                error,
            })
        }
    }
}

impl From<FirewallRefusal> for Refused {
    fn from(refusal: FirewallRefusal) -> Self {
        match refusal {
            FirewallRefusal::Unavailable(reason) => Self::Unavailable(reason),
            FirewallRefusal::ReadOnly(reason) => Self::ReadOnly(reason),
            FirewallRefusal::NoChange(reason) => Self::NoChange(reason),
            FirewallRefusal::Invalid(reason) => Self::Invalid(reason),
            FirewallRefusal::RulesChanged => Self::RulesChanged,
            FirewallRefusal::SshNotAllowed(ports) => Self::SshNotAllowed(ports),
            FirewallRefusal::SshRestricted(ports) => Self::SshRestricted(ports),
            FirewallRefusal::UnknownRule(rule) => Self::UnknownRule(rule),
            FirewallRefusal::Protected => Self::Protected,
        }
    }
}

pub fn describe(spec: &FirewallRuleSpec) -> String {
    describe_rule(spec)
}

/// What the server has to keep reachable.
#[derive(Debug)]
pub struct Protected {
    pub ports: Vec<RequiredPort>,
    /// Swarm nodes no rule can be written for.
    pub unknown_peers: Vec<String>,
}

/// The port hosts dial the panel on.
fn agent_port() -> u16 {
    laravel::config()
        .section::<Agent>()
        .iroh_bind
        .as_deref()
        .and_then(|listen| listen.trim().rsplit_once(':')?.1.parse().ok())
        .unwrap_or(DEFAULT_AGENT_PORT)
}

/// SSH, the agent link and Swarm's ports, for a host whose `sshd` answers on `sshd_ports`.
pub async fn protected_ports(server: &Server, sshd_ports: &[u16]) -> Result<Protected, String> {
    let peers = cluster::peers(server).await.map_err(|error| error.to_string())?;
    let ports = host_tasks::protected_ports(
        sshd_ports,
        u16::try_from(server.port).ok(),
        agent_port(),
        server.swarm_manager(),
        &peers.addresses,
    );
    Ok(Protected {
        ports,
        unknown_peers: peers.unknown,
    })
}

/// What the panel knows about the ports this server has to keep reachable.
async fn context(server: &Server) -> Result<FirewallContext, String> {
    let server_port = u16::try_from(server.port).map_err(|_| "The server's SSH port is invalid.".to_string())?;
    let peers = cluster::peers(server).await.map_err(|error| error.to_string())?;
    let panel_port = (server.is_local == Some(true)).then(|| laravel::config().section::<Servers>().panel_port);
    Ok(FirewallContext {
        server_port,
        agent_port: agent_port(),
        manager: server.swarm_manager(),
        peers: peers.addresses,
        unknown_peers: peers.unknown,
        panel_port,
        proxy: server.proxy_status == ProxyStatus::Running,
    })
}

async fn execute(
    server: &Server,
    executor: &CommandExecutor,
    rules: &Snapshot,
    edit: FirewallEdit,
) -> Result<(), String> {
    let link = ServerExecutor::new(server)?;
    let backend = match rules.model.kind {
        FirewallKind::Ufw => FirewallBackendKind::Ufw,
        _ => FirewallBackendKind::Firewalld,
    };
    Host::over(Some(&link), executor)
        .firewall()
        .edit(backend, rules.default_zone.clone(), edit)
        .await
        .map_err(String::from)
}

/// The host armed a rollback before turning the firewall on; only a new connection from here
/// disarms it.
async fn keep_on(server: &Server, link: &ServerExecutor, executor: &CommandExecutor) -> Result<(), String> {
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
    let edit = FirewallEdit::Add {
        spec,
        has_rules: snapshot.has_rules(),
    };
    let added = execute(server, executor, &snapshot, edit).await;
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
    let removed = execute(server, executor, &snapshot, removal_edit(removal)).await;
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
