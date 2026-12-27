//! Changes to a server's Fail2Ban, one at a time per server. Exit codes are not trusted: a ban or
//! unban is read back from the jail.

use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use ipnet::IpNet;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::fail2ban::{
    FAIL2BAN_SERVICE, JAIL_OVERRIDE_PATH, JailName, JailProperty, JailStatus, is_ignore_entry, jail_override,
    parse_affected, parse_ignore_list, parse_jail_status,
};
use os::file::FileMode;
use os::service::ServiceLogsBuilder;
use os::system::sshd;

use crate::actions::server_leases;
use crate::models::Server;
use crate::services::fail2ban::guard::{self, Protected, Refusal, Warning};
use crate::services::fail2ban::inspect::{self, ServiceState};
use crate::services::server::{inspection, snapshot};

const LEASE_SECONDS: i64 = 180;
const START_POLLS: u32 = 10;
const START_POLL_EVERY: Duration = Duration::from_millis(500);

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

fn failed(error: ExecError) -> String {
    inspection::failure(&error)
}

async fn run(server: &Server, operation: Operation) -> Result<Applied, Refused> {
    let executor = inspect::executor(server).await.map_err(Refused::Unavailable)?;
    let state = inspect::service_state(&executor).await.map_err(unavailable)?;
    if state == ServiceState::Missing {
        return Err(Refused::Unavailable("Fail2Ban is not installed on this server.".into()));
    }

    if let Operation::SetRunning(running) = operation {
        let detail = format!("fail2ban {}", if running { "started" } else { "stopped" });
        return Ok(Applied::new(detail, set_running(&executor, running).await));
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
            Ok(Applied::new(detail, ban(&executor, jail, ip).await))
        }
        Operation::Unban { jail, target } => {
            known(&jail)?;
            let text = block_text(target);
            let detail = format!("{text} in {jail}");
            Ok(Applied::new(detail, unban(&executor, jail, target).await))
        }
        Operation::WhitelistPanel => whitelist(&executor, jails).await,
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

async fn jail_status(executor: &CommandExecutor, jail: &JailName) -> Result<JailStatus, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .status()
        .run()
        .await
        .map_err(failed)?;
    parse_jail_status(&output.stdout).ok_or_else(|| failed(inspect::unreadable("status <jail>")))
}

/// Whether the jail holds exactly this address or block, however it spells it.
fn holds(status: &JailStatus, target: IpNet) -> bool {
    status.banned.iter().any(|entry| parse_target(entry) == Some(target))
}

/// An address or a block, as an unban takes it.
pub fn parse_target(text: &str) -> Option<IpNet> {
    let text = text.trim();
    text.parse::<IpAddr>()
        .map(IpNet::from)
        .or_else(|_| text.parse::<IpNet>())
        .ok()
}

fn block_text(target: IpNet) -> String {
    if target.prefix_len() == target.max_prefix_len() {
        target.addr().to_string()
    } else {
        target.to_string()
    }
}

async fn ban(executor: &CommandExecutor, jail: JailName, ip: IpAddr) -> Result<String, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .ban(ip)
        .run()
        .await
        .map_err(failed)?;
    if !holds(&jail_status(executor, &jail).await?, IpNet::from(ip)) {
        return Err(format!("Fail2Ban did not record the ban of {ip} in {jail}."));
    }
    Ok(match parse_affected(&output.stdout) {
        Some(0) => format!("{ip} was already banned in {jail}."),
        _ => format!("Banned {ip} in {jail}."),
    })
}

async fn unban(executor: &CommandExecutor, jail: JailName, target: IpNet) -> Result<String, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .unban(target)
        .run()
        .await
        .map_err(failed)?;
    let text = block_text(target);
    if holds(&jail_status(executor, &jail).await?, target) {
        return Err(format!("{text} is still banned in {jail}."));
    }
    Ok(match parse_affected(&output.stdout) {
        Some(0) => format!("{text} was not banned in {jail}."),
        _ => format!("Unbanned {text} from {jail}."),
    })
}

async fn ignored(executor: &CommandExecutor, jail: &JailName) -> Result<Vec<String>, ExecError> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .get(JailProperty::IgnoreIp)
        .run()
        .await?;
    Ok(parse_ignore_list(&output.stdout))
}

/// Writes the panel's addresses into every live jail's ignore list, on disk and in the running
/// server, and lifts any ban they are already under.
async fn whitelist(executor: &CommandExecutor, jails: Vec<JailName>) -> Result<Applied, Refused> {
    let panel = inspect::panel_addresses().await;
    if panel.is_empty() {
        return Err(Refused::NoPanelAddress);
    }
    if jails.is_empty() {
        return Err(Refused::NoJails);
    }
    let cli = OsCli::new(executor);
    if let Err(error) = cli.fail2ban().test_config().run().await {
        return Err(Refused::BadConfig(format!(
            "Fail2Ban's configuration already fails `fail2ban-client -t`, so the panel left it alone: {}",
            failed(error)
        )));
    }

    let mut lists = Vec::with_capacity(jails.len());
    for jail in &jails {
        let mut entries = ignored(executor, jail).await.map_err(unavailable)?;
        for ip in &panel {
            if !guard::covers(&entries, *ip) {
                entries.push(ip.to_string());
            }
        }
        if !entries.iter().all(|entry| is_ignore_entry(entry)) {
            return Err(Refused::BadConfig(format!(
                "Jail {jail} ignores an entry the panel cannot write back. Add the panel's address on the host."
            )));
        }
        lists.push((jail.clone(), entries));
    }
    let Some(content) = jail_override(&lists) else {
        return Err(Refused::BadConfig("The ignore lists could not be written.".into()));
    };

    let addresses = panel.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let detail = format!("panel {addresses}");
    let message = format!("Whitelisted {addresses}.");
    let outcome = write_override(executor, &content)
        .await
        .map_err(|error| error.to_string());
    let outcome = match outcome {
        Ok(()) => ignore_now(executor, &jails, &panel).await.map(|()| message),
        Err(error) => Err(error),
    };
    Ok(Applied::new(detail, outcome))
}

/// Replaces the panel's override file, putting the old one back if fail2ban rejects the new one.
async fn write_override(executor: &CommandExecutor, content: &str) -> Result<(), String> {
    let cli = OsCli::new(executor);
    let file = || cli.file_api().file(JAIL_OVERRIDE_PATH);
    let previous = match file().exists().run().await {
        Ok(_) => Some(file().read().execute().await.map_err(failed)?.stdout),
        Err(ExecError::CommandFailed { .. }) => None,
        Err(error) => return Err(failed(error)),
    };
    let write = async |content: &str| {
        file()
            .write_stdin()
            .atomic()
            .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
            .execute(content)
            .await
    };
    write(content).await.map_err(failed)?;

    let Err(rejected) = cli.fail2ban().test_config().run().await else {
        return Ok(());
    };
    let restored = match previous {
        Some(previous) => write(&previous).await,
        None => file().delete().run().await.map(drop),
    };
    Err(match restored {
        Ok(()) => format!(
            "Fail2Ban rejected the new file, so the panel removed it: {}",
            failed(rejected)
        ),
        Err(error) => format!(
            "Fail2Ban rejected {JAIL_OVERRIDE_PATH} and it could not be restored; check it on the host: {}",
            failed(error)
        ),
    })
}

/// The running server learns the addresses without a reload, which would drop runtime state.
async fn ignore_now(executor: &CommandExecutor, jails: &[JailName], panel: &[IpAddr]) -> Result<(), String> {
    let fail2ban = OsCli::new(executor).fail2ban();
    for jail in jails {
        let current = ignored(executor, jail).await.map_err(failed)?;
        let banned = jail_status(executor, jail).await?;
        for ip in panel {
            if !guard::covers(&current, *ip) {
                fail2ban
                    .jail(jail.clone())
                    .add_ignore(*ip)
                    .run()
                    .await
                    .map_err(failed)?;
            }
            if holds(&banned, IpNet::from(*ip)) {
                unban(executor, jail.clone(), IpNet::from(*ip)).await?;
            }
        }
    }
    Ok(())
}

async fn set_running(executor: &CommandExecutor, running: bool) -> Result<String, String> {
    let service = || OsCli::new(executor).service_api().service(FAIL2BAN_SERVICE);
    if !running {
        service().disable().now().run().await.map_err(failed)?;
        return Ok("Fail2Ban stopped.".into());
    }
    let started = service().enable().now().run().await.map_err(failed);
    if started.is_ok() {
        // The unit is active before its socket answers.
        for _ in 0..START_POLLS {
            if inspect::service_state(executor).await.map_err(failed)? == ServiceState::Running {
                return Ok("Fail2Ban started.".into());
            }
            tokio::time::sleep(START_POLL_EVERY).await;
        }
    }
    let log = ServiceLogsBuilder::new(executor, FAIL2BAN_SERVICE.to_string(), "8")
        .run()
        .await
        .map(|output| output.stdout.trim().to_string())
        .unwrap_or_default();
    let reason = started.err().unwrap_or_else(|| "Fail2Ban did not stay up.".into());
    Err(format!("{reason}\n{log}").trim().to_string())
}
