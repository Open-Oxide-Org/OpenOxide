//! Multi-step changes to a host's firewall and Fail2Ban. Deciding whether a change is safe, and
//! proving a new connection still gets in, is the panel's.

mod fail2ban;

use std::net::IpAddr;
use std::time::Duration;

use ipnet::IpNet;
use os::OsCli;
use os::exec::ExecError;
use os::fail2ban::{JailName, is_ignore_entry, jail_override};
use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RichRule, RuleAction, RuleComment, RuleSource};
use serde::{Deserialize, Serialize};

pub use fail2ban::{ignore_list_covers, parse_ban_ip, parse_ban_target};

use crate::{ctx, host_task};

const ROLLBACK_UNIT: &str = "openoxide-fw-rollback";
const ROLLBACK_TIMER: &str = "openoxide-fw-rollback.timer";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallBackendKind {
    Ufw,
    Firewalld,
}

/// One change to the rules of a firewall.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum FirewallEdit {
    Disable,
    Add {
        spec: FirewallRuleSpec,
        /// ufw has no first position to prepend to in an empty list.
        has_rules: bool,
    },
    DeleteUfw {
        spec: FirewallRuleSpec,
    },
    RemovePort {
        zone: String,
        port: PortSpec,
        protocol: NetworkProtocol,
    },
    RemoveService {
        zone: String,
        name: String,
    },
    RemoveRich {
        zone: String,
        rule: RichRule,
    },
}

fn host_failure(error: ExecError) -> String {
    match &error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
        _ => error.to_string(),
    }
}

/// Applies one rule change; `zone` is where new firewalld rules go.
#[host_task]
pub async fn edit_firewall(backend: FirewallBackendKind, zone: String, edit: FirewallEdit) -> Result<(), String> {
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    let ufw = os.firewall().ufw();
    let firewalld = os.firewall().firewalld();
    match edit {
        FirewallEdit::Disable => match backend {
            FirewallBackendKind::Ufw => os.firewall().disable().run().await,
            FirewallBackendKind::Firewalld => os.service_api().service("firewalld").disable().now().run().await,
        }
        .map(drop)
        .map_err(host_failure),
        FirewallEdit::Add { spec, has_rules } => {
            if backend == FirewallBackendKind::Ufw {
                let add = ufw.add(spec);
                let add = if has_rules { add.prepend() } else { add };
                return add.run().await.map(drop).map_err(host_failure);
            }
            let (Some(port), Some(protocol)) = (spec.port, spec.protocol) else {
                return Err("firewalld needs a port and a protocol.".into());
            };
            // Both the running and the saved firewall, without a reload that drops others' rules.
            for permanent in [false, true] {
                let change = if spec.action == RuleAction::Allow && spec.source == RuleSource::Any {
                    firewalld.add_port(&zone, port, protocol)
                } else {
                    let rule = RichRule::from_spec(&spec).ok_or("That rule cannot be written for firewalld.")?;
                    firewalld.add_rich(&zone, &rule)
                };
                change.permanent(permanent).run().await.map_err(host_failure)?;
            }
            Ok(())
        }
        FirewallEdit::DeleteUfw { spec } => ufw.delete(spec).run().await.map(drop).map_err(host_failure),
        removal => {
            for permanent in [false, true] {
                let change = match &removal {
                    FirewallEdit::RemovePort { zone, port, protocol } => firewalld.remove_port(zone, *port, *protocol),
                    FirewallEdit::RemoveService { zone, name } => firewalld.remove_service(zone, name),
                    FirewallEdit::RemoveRich { zone, rule } => firewalld.remove_rich(zone, rule),
                    _ => return Ok(()),
                };
                change.permanent(permanent).run().await.map_err(host_failure)?;
            }
            Ok(())
        }
    }
}

/// A rule to open before the firewall goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRule {
    pub spec: FirewallRuleSpec,
    /// Only ufw keeps comments.
    pub comment: Option<RuleComment>,
}

/// Opens `open`, arms a timer that turns the firewall off again, then turns it on. The timer is left
/// armed for the caller to stop once a new connection has got in.
#[host_task]
pub async fn arm_firewall(
    backend: FirewallBackendKind,
    zone: String,
    open: Vec<OpenRule>,
    has_rules: bool,
    rollback_secs: u64,
) -> Result<(), String> {
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    let is_ufw = backend == FirewallBackendKind::Ufw;

    let mut has_rules = has_rules;
    for OpenRule { spec, comment } in open {
        if is_ufw {
            let add = os.firewall().ufw().add(spec);
            let add = if has_rules { add.prepend() } else { add };
            let add = match comment {
                Some(comment) => add.comment(comment),
                None => add,
            };
            add.run().await.map_err(host_failure)?;
            has_rules = true;
        } else if let (Some(port), Some(protocol)) = (spec.port, spec.protocol) {
            let firewalld = os.firewall().firewalld();
            let add = if spec.source == RuleSource::Any {
                firewalld.offline_add_port(&zone, port, protocol)
            } else {
                let rule = RichRule::from_spec(&spec).ok_or("That rule cannot be written for firewalld.")?;
                firewalld.offline_add_rich(&zone, &rule)
            };
            add.run().await.map_err(host_failure)?;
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
        .on_active(Duration::from_secs(rollback_secs))
        .collect()
        .run()
        .await
        .map_err(|error| {
            format!(
                "The firewall was left off: no rollback timer could be set ({})",
                host_failure(error)
            )
        })?;

    if is_ufw {
        os.firewall().enable().run().await
    } else {
        os.service_api().service("firewalld").enable().now().run().await
    }
    .map(drop)
    .map_err(host_failure)
}

/// Keeps the firewall on: stops the timer [`arm_firewall`] left.
#[host_task]
pub async fn confirm_firewall() -> Result<(), String> {
    ctx::os()
        .cli()
        .service_api()
        .service(ROLLBACK_TIMER)
        .stop()
        .run()
        .await
        .map(drop)
        .map_err(|error| {
            format!(
                "The firewall is on, but its rollback timer could not be stopped and will turn it off: {}",
                host_failure(error)
            )
        })
}

/// Bans and reads the jail back, as exit codes are not to be trusted.
#[host_task]
pub async fn ban_address(jail: String, ip: IpAddr) -> Result<String, String> {
    let executor = ctx::executor();
    fail2ban::ban(&executor, jail_name(&jail)?, ip).await
}

#[host_task]
pub async fn unban_address(jail: String, target: IpNet) -> Result<String, String> {
    let executor = ctx::executor();
    fail2ban::unban(&executor, jail_name(&jail)?, target).await
}

#[host_task]
pub async fn set_fail2ban_running(running: bool) -> Result<String, String> {
    fail2ban::set_running(&ctx::executor(), running).await
}

/// How a whitelist ended: left alone for what the host's configuration says, or applied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WhitelistOutcome {
    BadConfig { reason: String },
    Unavailable { reason: String },
    Applied { error: Option<String> },
}

/// Writes `addresses` into every one of `jails`' ignore lists, on disk and in the running server,
/// and lifts any ban they are already under.
#[host_task]
pub async fn whitelist_addresses(jails: Vec<String>, addresses: Vec<IpAddr>) -> Result<WhitelistOutcome, String> {
    let executor = ctx::executor();
    let jails: Vec<JailName> = jails.iter().map(|jail| jail_name(jail)).collect::<Result<_, _>>()?;
    let cli = OsCli::new(&executor);
    if let Err(error) = cli.fail2ban().test_config().run().await {
        return Ok(WhitelistOutcome::BadConfig {
            reason: format!(
                "Fail2Ban's configuration already fails `fail2ban-client -t`, so the panel left it alone: {}",
                host_failure(error)
            ),
        });
    }

    let mut lists = Vec::with_capacity(jails.len());
    for jail in &jails {
        let mut entries = match fail2ban::ignored(&executor, jail).await {
            Ok(entries) => entries,
            Err(error) => {
                return Ok(WhitelistOutcome::Unavailable {
                    reason: host_failure(error),
                });
            }
        };
        for ip in &addresses {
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

    let outcome = match fail2ban::write_override(&executor, &content).await {
        Ok(()) => fail2ban::ignore_now(&executor, &jails, &addresses).await,
        Err(error) => Err(error),
    };
    Ok(WhitelistOutcome::Applied { error: outcome.err() })
}

fn jail_name(name: &str) -> Result<JailName, String> {
    JailName::parse(name).ok_or_else(|| format!("{name:?} is not a jail name."))
}
