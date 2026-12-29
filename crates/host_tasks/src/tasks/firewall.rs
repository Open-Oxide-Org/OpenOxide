//! Multi-step changes to a host's firewall. Deciding whether a change is safe, and proving a new
//! connection still gets in, is the panel's.

use agent_proto_macros::host_service;

use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RichRule, RuleComment};

use crate::prelude::*;
use crate::runtime::error::host_failure;

#[host_service]
impl Firewall {
    /// Applies one rule change.
    #[task(EditFirewall)]
    async fn edit(
        backend: FirewallBackendKind,
        /// Where new firewalld rules go.
        zone: String,
        edit: FirewallEdit,
    ) -> Result<(), String> {
        crate::services::firewall::edit(backend, zone, edit).await
    }

    /// Opens `open`, arms a timer that turns the firewall off again, then turns it on. The timer is left
    /// armed for the caller to stop once a new connection has got in.
    #[task(ArmFirewall)]
    async fn arm(
        backend: FirewallBackendKind,
        zone: String,
        open: Vec<OpenRule>,
        has_rules: bool,
        rollback_secs: u64,
    ) -> Result<(), String> {
        crate::services::firewall::arm(backend, zone, open, has_rules, rollback_secs).await
    }

    /// Keeps the firewall on: stops the timer [`arm_firewall`] left.
    #[task(ConfirmFirewall)]
    async fn confirm() -> Result<(), String> {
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
                    host_failure(&error)
                )
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallBackendKind {
    Ufw,
    Firewalld,
}

pub(crate) const ROLLBACK_TIMER: &str = "openoxide-fw-rollback.timer";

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

/// A rule to open before the firewall goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRule {
    pub spec: FirewallRuleSpec,
    /// Only ufw keeps comments.
    pub comment: Option<RuleComment>,
}
