//! Changes to a server's Fail2Ban, one at a time per server. Exit codes are not trusted: a ban or
//! unban is read back from the jail.

use std::fmt;
use std::net::IpAddr;

use host_tasks::WhitelistOutcome;
use ipnet::IpNet;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::fail2ban::JailName;
use os::system::sshd;

pub use host_tasks::parse_ban_target as parse_target;

use crate::actions::server_leases;
use crate::models::Server;
use crate::services::fail2ban::guard::{self, Protected, Refusal, Warning};
use crate::services::fail2ban::inspect::{self, ServiceState};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::{inspection, snapshot};

const LEASE_SECONDS: i64 = 180;
#[derive(Clone, Debug)]
pub enum Operation {
    Ban {
        jail: JailName,
        ip: IpAddr,
        admin: Option<IpAddr>,
        acknowledged: bool,
    },
    Unban {
        jail: JailName,
        target: IpNet,
    },
    WhitelistPanel,
    SetRunning(bool),
}

/// Why nothing on the host was changed.
#[derive(Debug)]
pub enum Refused {
    Busy,
    Unavailable(String),
    NotRunning,
    UnknownJail(JailName),
    Guard(IpAddr, Refusal),
    Unconfirmed(IpAddr, Warning),
    NoPanelAddress,
    NoJails,
    BadConfig(String),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("Another operation is running on this server. Try again when it finishes."),
            Self::Unavailable(reason) | Self::BadConfig(reason) => f.write_str(reason),
            Self::NotRunning => f.write_str("Fail2Ban is not running on this server. Start it first."),
            Self::UnknownJail(jail) => write!(f, "Fail2Ban has no jail named {jail}."),
            Self::Guard(ip, Refusal::NotRoutable) => write!(
                f,
                "{ip} is a loopback, unspecified, multicast or link-local address. Ban a remote address instead."
            ),
            Self::Guard(ip, Refusal::Panel) => write!(
                f,
                "{ip} is this panel's own address. Banning it would cut the panel off from the server."
            ),
            Self::Guard(ip, Refusal::Server) => write!(f, "{ip} is this server's own address."),
            Self::Guard(ip, Refusal::You) => write!(
                f,
                "{ip} is the address you are connected from. Banning it could lock you out."
            ),
            Self::Unconfirmed(ip, Warning::KnownServer) => write!(
                f,
                "{ip} belongs to another of your servers. Banning it can break Swarm or backups between them."
            ),
            Self::Unconfirmed(ip, Warning::ConnectedSsh) => write!(f, "{ip} has an SSH session open right now."),
            Self::NoPanelAddress => {
                f.write_str("The panel could not determine its own address. Set OPENOXIDE_PUBLIC_IP and try again.")
            }
            Self::NoJails => f.write_str("No jail is enabled, so there is nothing to whitelist the panel in."),
        }
    }
}

/// A change that reached the host, whether or not the host carried it out.
#[derive(Debug)]
pub struct Applied {
    /// What was asked, for the audit log: `203.0.113.7 in sshd`.
    pub detail: String,
    /// What to tell the person when it worked.
    pub message: String,
    pub error: Option<String>,
}

impl Applied {
    fn new(detail: String, outcome: Result<String, String>) -> Self {
        let (message, error) = match outcome {
            Ok(message) => (message, None),
            Err(error) => (String::new(), Some(error)),
        };
        Self { detail, message, error }
    }
}

pub async fn apply(server: &Server, operation: Operation) -> laravel::Result<Result<Applied, Refused>> {
    let held = server_leases::holding(server.id, LEASE_SECONDS, run(server, operation)).await?;
    // Even a failed change may have altered the host.
    snapshot::invalidate(server.id).await?;
    Ok(held.unwrap_or(Err(Refused::Busy)))
}

fn unavailable(error: ExecError) -> Refused {
    Refused::Unavailable(inspection::failure(&error))
}

async fn run(server: &Server, operation: Operation) -> Result<Applied, Refused> {
    let link = ServerExecutor::new(server).map_err(Refused::Unavailable)?;
    let executor = inspect::executor(server).await.map_err(Refused::Unavailable)?;
    let state = inspect::service_state(&executor).await.map_err(unavailable)?;
    if state == ServiceState::Missing {
        return Err(Refused::Unavailable("Fail2Ban is not installed on this server.".into()));
    }

    if let Operation::SetRunning(running) = operation {
        let detail = format!("fail2ban {}", if running { "started" } else { "stopped" });
        return Ok(Applied::new(
            detail,
            Host::over(Some(&link), &executor)
                .fail2ban()
                .set_running(running)
                .await
                .map_err(String::from),
        ));
    }
    if state != ServiceState::Running {
        return Err(Refused::NotRunning);
    }
    let jails = inspect::jail_names(&executor).await.map_err(unavailable)?;
    let known = |jail: &JailName| match jails.contains(jail) {
        true => Ok(()),
        false => Err(Refused::UnknownJail(jail.clone())),
    };

    match operation {
        Operation::Ban {
            jail,
            ip,
            admin,
            acknowledged,
        } => {
            known(&jail)?;
            let protected = protected(server, &executor, admin).await.map_err(unavailable)?;
            match guard::check(ip, &protected) {
                Err(refusal) => return Err(Refused::Guard(ip, refusal)),
                Ok(Some(warning)) if !acknowledged => return Err(Refused::Unconfirmed(ip, warning)),
                Ok(_) => {}
            }
            let detail = format!("{ip} in {jail}");
            Ok(Applied::new(
                detail,
                Host::over(Some(&link), &executor)
                    .fail2ban()
                    .ban_address(jail.to_string(), ip)
                    .await
                    .map_err(String::from),
            ))
        }
        Operation::Unban { jail, target } => {
            known(&jail)?;
            // A single address reads as one, not as a `/32`.
            let text = match target.prefix_len() == target.max_prefix_len() {
                true => target.addr().to_string(),
                false => target.to_string(),
            };
            let detail = format!("{text} in {jail}");
            Ok(Applied::new(
                detail,
                Host::over(Some(&link), &executor)
                    .fail2ban()
                    .unban_address(jail.to_string(), target)
                    .await
                    .map_err(String::from),
            ))
        }
        Operation::WhitelistPanel => whitelist(&link, &executor, jails).await,
        Operation::SetRunning(_) => unreachable!("handled before the jails are read"),
    }
}

async fn protected(server: &Server, executor: &CommandExecutor, admin: Option<IpAddr>) -> Result<Protected, ExecError> {
    let cli = OsCli::new(executor);
    let mut own = guard::parse_interface_addresses(&cli.network().addresses().run().await?.stdout);
    own.extend(inspect::resolve(&server.host).await);
    own.extend(server.public_ip.as_deref().and_then(guard::parse_ip));

    let mut ssh_ports = match cli.system().sshd_config().run().await {
        Ok(output) => sshd::parse_ports(&output.stdout),
        Err(_) => Vec::new(),
    };
    ssh_ports.extend(u16::try_from(server.port).ok());
    ssh_ports.sort_unstable();
    ssh_ports.dedup();
    let mut ssh_clients = Vec::new();
    for port in ssh_ports {
        ssh_clients.extend(guard::parse_peers(
            &cli.network().established_tcp(port).run().await?.stdout,
        ));
    }

    let peers = server
        .accessible_peers()
        .await
        .map_err(|error| ExecError::CommandFailed {
            code: None,
            stderr: error.to_string(),
        })?;
    let known_servers = peers
        .iter()
        .filter(|peer| peer.id != server.id)
        .flat_map(|peer| [Some(peer.host.as_str()), peer.public_ip.as_deref()])
        .flatten()
        .filter_map(guard::parse_ip)
        .collect();

    Ok(Protected {
        panel: inspect::panel_addresses().await,
        server: own,
        admin,
        known_servers,
        ssh_clients,
    })
}

/// Writes the panel's addresses into every live jail's ignore list, and lifts any ban they are under.
async fn whitelist(
    link: &ServerExecutor,
    executor: &CommandExecutor,
    jails: Vec<JailName>,
) -> Result<Applied, Refused> {
    let panel = inspect::panel_addresses().await;
    if panel.is_empty() {
        return Err(Refused::NoPanelAddress);
    }
    if jails.is_empty() {
        return Err(Refused::NoJails);
    }
    let addresses = panel.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let detail = format!("panel {addresses}");
    let error = match Host::over(Some(link), executor)
        .fail2ban()
        .whitelist(jails.iter().map(ToString::to_string).collect(), panel)
        .await
        .map_err(String::from)
    {
        Ok(WhitelistOutcome::BadConfig { reason }) => return Err(Refused::BadConfig(reason)),
        Ok(WhitelistOutcome::Unavailable { reason }) => return Err(Refused::Unavailable(reason)),
        Ok(WhitelistOutcome::Applied { error }) => error,
        Err(error) => Some(error),
    };
    let outcome = match error {
        None => Ok(format!("Whitelisted {addresses}.")),
        Some(error) => Err(error),
    };
    Ok(Applied::new(detail, outcome))
}
