//! The Fail2Ban steps behind the security tasks.

use std::net::IpAddr;
use std::time::Duration;

use ipnet::IpNet;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::fail2ban::{
    FAIL2BAN_CLIENT, FAIL2BAN_SERVICE, JAIL_OVERRIDE_PATH, JailName, JailProperty, JailStatus, parse_affected,
    parse_ignore_list, parse_jail_status,
};
use os::file::FileMode;
use os::service::ServiceLogsBuilder;

use super::host_failure;

const START_POLLS: u32 = 10;
const START_POLL_EVERY: Duration = Duration::from_millis(500);

/// An address or a block, as an unban takes it.
pub fn parse_ban_target(text: &str) -> Option<IpNet> {
    let text = text.trim();
    text.parse::<IpAddr>()
        .map(IpNet::from)
        .or_else(|_| text.parse::<IpNet>())
        .ok()
}

/// One address, with an IPv4-mapped IPv6 one read as IPv4. Blocks and zones are not addresses.
pub fn parse_ban_ip(text: &str) -> Option<IpAddr> {
    text.trim().parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
}

/// Whether an ignore list already holds the address, by itself or inside a block.
pub fn ignore_list_covers(entries: &[String], ip: IpAddr) -> bool {
    entries
        .iter()
        .any(|entry| parse_ban_ip(entry) == Some(ip) || entry.parse::<IpNet>().is_ok_and(|block| block.contains(&ip)))
}

async fn jail_status(executor: &CommandExecutor, jail: &JailName) -> Result<JailStatus, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .status()
        .run()
        .await
        .map_err(host_failure)?;
    parse_jail_status(&output.stdout)
        .ok_or_else(|| format!("The panel could not read `{FAIL2BAN_CLIENT} status <jail>` on this host."))
}

/// Whether the jail holds exactly this address or block, however it spells it.
fn holds(status: &JailStatus, target: IpNet) -> bool {
    status
        .banned
        .iter()
        .any(|entry| parse_ban_target(entry) == Some(target))
}

fn block_text(target: IpNet) -> String {
    if target.prefix_len() == target.max_prefix_len() {
        target.addr().to_string()
    } else {
        target.to_string()
    }
}

pub(super) async fn ban(executor: &CommandExecutor, jail: JailName, ip: IpAddr) -> Result<String, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .ban(ip)
        .run()
        .await
        .map_err(host_failure)?;
    if !holds(&jail_status(executor, &jail).await?, IpNet::from(ip)) {
        return Err(format!("Fail2Ban did not record the ban of {ip} in {jail}."));
    }
    Ok(match parse_affected(&output.stdout) {
        Some(0) => format!("{ip} was already banned in {jail}."),
        _ => format!("Banned {ip} in {jail}."),
    })
}

pub(super) async fn unban(executor: &CommandExecutor, jail: JailName, target: IpNet) -> Result<String, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .unban(target)
        .run()
        .await
        .map_err(host_failure)?;
    let text = block_text(target);
    if holds(&jail_status(executor, &jail).await?, target) {
        return Err(format!("{text} is still banned in {jail}."));
    }
    Ok(match parse_affected(&output.stdout) {
        Some(0) => format!("{text} was not banned in {jail}."),
        _ => format!("Unbanned {text} from {jail}."),
    })
}

pub(super) async fn ignored(executor: &CommandExecutor, jail: &JailName) -> Result<Vec<String>, ExecError> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .get(JailProperty::IgnoreIp)
        .run()
        .await?;
    Ok(parse_ignore_list(&output.stdout))
}

/// Replaces the panel's override file, putting the old one back if fail2ban rejects the new one.
pub(super) async fn write_override(executor: &CommandExecutor, content: &str) -> Result<(), String> {
    let cli = OsCli::new(executor);
    let file = || cli.file_api().file(JAIL_OVERRIDE_PATH);
    let previous = match file().exists().run().await {
        Ok(_) => Some(file().read().execute().await.map_err(host_failure)?.stdout),
        Err(ExecError::CommandFailed { .. }) => None,
        Err(error) => return Err(host_failure(error)),
    };
    let write = async |content: &str| {
        file()
            .write_stdin()
            .atomic()
            .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
            .execute(content)
            .await
    };
    write(content).await.map_err(host_failure)?;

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
            host_failure(rejected)
        ),
        Err(error) => format!(
            "Fail2Ban rejected {JAIL_OVERRIDE_PATH} and it could not be restored; check it on the host: {}",
            host_failure(error)
        ),
    })
}

/// The running server learns the addresses without a reload, which would drop runtime state.
pub(super) async fn ignore_now(executor: &CommandExecutor, jails: &[JailName], panel: &[IpAddr]) -> Result<(), String> {
    let fail2ban = OsCli::new(executor).fail2ban();
    for jail in jails {
        let current = ignored(executor, jail).await.map_err(host_failure)?;
        let banned = jail_status(executor, jail).await?;
        for ip in panel {
            if !ignore_list_covers(&current, *ip) {
                fail2ban
                    .jail(jail.clone())
                    .add_ignore(*ip)
                    .run()
                    .await
                    .map_err(host_failure)?;
            }
            if holds(&banned, IpNet::from(*ip)) {
                unban(executor, jail.clone(), IpNet::from(*ip)).await?;
            }
        }
    }
    Ok(())
}

pub(super) async fn set_running(executor: &CommandExecutor, running: bool) -> Result<String, String> {
    let service = || OsCli::new(executor).service_api().service(FAIL2BAN_SERVICE);
    if !running {
        service().disable().now().run().await.map_err(host_failure)?;
        return Ok("Fail2Ban stopped.".into());
    }
    let started = service().enable().now().run().await.map_err(host_failure);
    if started.is_ok() {
        // The unit is active before its socket answers.
        for _ in 0..START_POLLS {
            if answers(executor).await.map_err(host_failure)? {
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

async fn answers(executor: &CommandExecutor) -> Result<bool, ExecError> {
    let cli = OsCli::new(executor);
    if cli.has_command(FAIL2BAN_CLIENT).run().await.is_err() {
        return Ok(false);
    }
    match cli.fail2ban().ping().run().await {
        Ok(_) => Ok(true),
        // A socket that cannot be opened for lack of rights says nothing about the service.
        Err(ExecError::CommandFailed { stderr, .. }) if !stderr.contains("Permission denied") => Ok(false),
        Err(error) => Err(error),
    }
}
