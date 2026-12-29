use crate::prelude::*;
use crate::runtime::error::host_failure;
use crate::tasks::firewall::{FirewallBackendKind, FirewallEdit, OpenRule, ROLLBACK_TIMER};
use os::firewall::{RichRule, RuleAction, RuleSource};
use std::time::Duration;

/// Applies one rule change.
pub(crate) async fn edit(backend: FirewallBackendKind, zone: String, edit: FirewallEdit) -> Result<(), String> {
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
        .host_err(),
        FirewallEdit::Add { spec, has_rules } => {
            if backend == FirewallBackendKind::Ufw {
                let add = ufw.add(spec);
                let add = if has_rules { add.prepend() } else { add };
                return add.run().await.map(drop).host_err();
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
                change.permanent(permanent).run().await.host_err()?;
            }
            Ok(())
        }
        FirewallEdit::DeleteUfw { spec } => ufw.delete(spec).run().await.map(drop).host_err(),
        removal => {
            for permanent in [false, true] {
                let change = match &removal {
                    FirewallEdit::RemovePort { zone, port, protocol } => firewalld.remove_port(zone, *port, *protocol),
                    FirewallEdit::RemoveService { zone, name } => firewalld.remove_service(zone, name),
                    FirewallEdit::RemoveRich { zone, rule } => firewalld.remove_rich(zone, rule),
                    _ => return Ok(()),
                };
                change.permanent(permanent).run().await.host_err()?;
            }
            Ok(())
        }
    }
}

/// Opens `open`, arms a timer that turns the firewall off again, then turns it on. The timer is left
/// armed for the caller to stop once a new connection has got in.
pub(crate) async fn arm(
    backend: FirewallBackendKind,
    zone: String,
    open: Vec<OpenRule>,
    has_rules: bool,
    rollback_secs: u64,
) -> Result<(), String> {
    let zone = &zone;
    let mut has_rules = has_rules;
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    let is_ufw = backend == FirewallBackendKind::Ufw;

    for OpenRule { spec, comment } in open {
        if is_ufw {
            let add = os.firewall().ufw().add(spec);
            let add = if has_rules { add.prepend() } else { add };
            let add = match comment {
                Some(comment) => add.comment(comment),
                None => add,
            };
            add.run().await.host_err()?;
            has_rules = true;
        } else if let (Some(port), Some(protocol)) = (spec.port, spec.protocol) {
            let firewalld = os.firewall().firewalld();
            let add = if spec.source == RuleSource::Any {
                firewalld.offline_add_port(zone, port, protocol)
            } else {
                let rule = RichRule::from_spec(&spec).ok_or("That rule cannot be written for firewalld.")?;
                firewalld.offline_add_rich(zone, &rule)
            };
            add.run().await.host_err()?;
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
                host_failure(&error)
            )
        })?;

    if is_ufw {
        os.firewall().enable().run().await
    } else {
        os.service_api().service("firewalld").enable().now().run().await
    }
    .map(drop)
    .host_err()
}

pub(crate) const ROLLBACK_UNIT: &str = "openoxide-fw-rollback";
