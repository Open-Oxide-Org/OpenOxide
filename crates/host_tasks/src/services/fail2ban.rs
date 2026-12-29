use crate::prelude::*;
use crate::runtime::error::host_failure;
use crate::tasks::fail2ban::WhitelistOutcome;
use ipnet::IpNet;
use os::exec::CommandExecutor;
use os::fail2ban::{
    FAIL2BAN_CLIENT, JAIL_OVERRIDE_PATH, JailName, JailProperty, JailStatus, is_ignore_entry, jail_override,
    parse_affected, parse_ignore_list, parse_jail_status,
};
use os::file::FileMode;
use std::net::IpAddr;
use std::time::Duration;

/// Writes `addresses` into every one of `jails`' ignore lists, on disk and in the running server,
/// and lifts any ban they are already under.
pub(crate) async fn whitelist(jails: Vec<String>, addresses: Vec<IpAddr>) -> Result<WhitelistOutcome, String> {
    let jails = &jails;
    let addresses = &addresses;
    let executor = ctx::executor();
    let jails: Vec<JailName> = jails.iter().map(|jail| jail_name(jail)).collect::<Result<_, _>>()?;
    let cli = OsCli::new(&executor);
    if let Err(error) = cli.fail2ban().test_config().run().await {
        return Ok(WhitelistOutcome::BadConfig {
            reason: format!(
                "Fail2Ban's configuration already fails `fail2ban-client -t`, so the panel left it alone: {}",
                host_failure(&error)
            ),
        });
    }

    let mut lists = Vec::with_capacity(jails.len());
    for jail in &jails {
        let mut entries = match ignored(&executor, jail).await {
            Ok(entries) => entries,
            Err(error) => {
                return Ok(WhitelistOutcome::Unavailable {
                    reason: host_failure(&error),
                });
            }
        };
        for ip in addresses {
            if !ignore_list_covers(&entries, *ip) {
                entries.push(ip.to_string());
            }
        }
        if !entries.iter().all(|entry| is_ignore_entry(entry)) {
            return Ok(WhitelistOutcome::BadConfig {
                reason: format!(
                    "Jail {jail} ignores an entry the panel cannot write back. Add the panel's address on the host."
                ),
            });
        }
        lists.push((jail.clone(), entries));
    }
    let Some(content) = jail_override(&lists) else {
        return Ok(WhitelistOutcome::BadConfig {
            reason: "The ignore lists could not be written.".into(),
        });
    };

    let outcome = match write_override(&executor, &content).await {
        Ok(()) => ignore_now(&executor, &jails, addresses).await,
        Err(error) => Err(error),
    };
    Ok(WhitelistOutcome::Applied { error: outcome.err() })
}

/// Replaces the panel's override file, putting the old one back if fail2ban rejects the new one.
pub(crate) async fn write_override(executor: &CommandExecutor, content: &str) -> Result<(), String> {
    let cli = OsCli::new(executor);
    let file = || cli.file_api().file(JAIL_OVERRIDE_PATH);
    let previous = match file().exists().run().await {
        Ok(_) => Some(file().read().execute().await.host_err()?.stdout),
        Err(ExecError::CommandFailed { .. }) => None,
        Err(error) => return Err(host_failure(&error)),
    };
    let write = async |content: &str| {
        file()
            .write_stdin()
            .atomic()
            .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
            .execute(content)
            .await
    };
    write(content).await.host_err()?;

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
            host_failure(&rejected)
        ),
        Err(error) => format!(
            "Fail2Ban rejected {JAIL_OVERRIDE_PATH} and it could not be restored; check it on the host: {}",
            host_failure(&error)
        ),
    })
}

/// The running server learns the addresses without a reload, which would drop runtime state.
pub(crate) async fn ignore_now(executor: &CommandExecutor, jails: &[JailName], panel: &[IpAddr]) -> Result<(), String> {
    let fail2ban = OsCli::new(executor).fail2ban();
    for jail in jails {
        let current = ignored(executor, jail).await.host_err()?;
        let banned = jail_status(executor, jail).await?;
        for ip in panel {
            if !ignore_list_covers(&current, *ip) {
                fail2ban.jail(jail.clone()).add_ignore(*ip).run().await.host_err()?;
            }
            if holds(&banned, IpNet::from(*ip)) {
                unban(executor, jail.clone(), IpNet::from(*ip)).await?;
            }
        }
    }
    Ok(())
}

pub(crate) const START_POLLS: u32 = 10;

pub(crate) const START_POLL_EVERY: Duration = Duration::from_millis(500);

pub(crate) async fn answers(executor: &CommandExecutor) -> Result<bool, ExecError> {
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

pub(crate) async fn jail_status(executor: &CommandExecutor, jail: &JailName) -> Result<JailStatus, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .status()
        .run()
        .await
        .host_err()?;
    parse_jail_status(&output.stdout)
        .ok_or_else(|| format!("The panel could not read `{FAIL2BAN_CLIENT} status <jail>` on this host."))
}

/// Whether the jail holds exactly this address or block, however it spells it.
pub(crate) fn holds(status: &JailStatus, target: IpNet) -> bool {
    status
        .banned
        .iter()
        .any(|entry| parse_ban_target(entry) == Some(target))
}

pub(crate) fn block_text(target: IpNet) -> String {
    if target.prefix_len() == target.max_prefix_len() {
        target.addr().to_string()
    } else {
        target.to_string()
    }
}

pub(crate) async fn unban(executor: &CommandExecutor, jail: JailName, target: IpNet) -> Result<String, String> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .unban(target)
        .run()
        .await
        .host_err()?;
    let text = block_text(target);
    if holds(&jail_status(executor, &jail).await?, target) {
        return Err(format!("{text} is still banned in {jail}."));
    }
    Ok(match parse_affected(&output.stdout) {
        Some(0) => format!("{text} was not banned in {jail}."),
        _ => format!("Unbanned {text} from {jail}."),
    })
}

pub(crate) async fn ignored(executor: &CommandExecutor, jail: &JailName) -> Result<Vec<String>, ExecError> {
    let output = OsCli::new(executor)
        .fail2ban()
        .jail(jail.clone())
        .get(JailProperty::IgnoreIp)
        .run()
        .await?;
    Ok(parse_ignore_list(&output.stdout))
}

pub(crate) fn jail_name(name: &str) -> Result<JailName, String> {
    JailName::parse(name).ok_or_else(|| format!("{name:?} is not a jail name."))
}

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
