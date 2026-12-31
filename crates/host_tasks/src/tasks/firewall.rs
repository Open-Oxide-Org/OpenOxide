//! Multi-step changes to a host's firewall. Deciding whether a change is safe, and proving a new
//! connection still gets in, is the panel's.

use std::net::IpAddr;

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

    /// Reads the firewall, refuses what would cut somebody off, and applies `change`, all on the
    /// host. Turning it on leaves its rollback timer armed for [`confirm_firewall`].
    #[task(ChangeFirewall)]
    async fn change(
        change: FirewallChange,
        /// What the panel knows must stay reachable; not needed to turn the firewall off.
        context: Option<FirewallContext>,
        /// Whether SSH may be left open to some addresses only.
        allow_restricted: bool,
        rollback_secs: u64,
    ) -> Result<FirewallChangeOutcome, String> {
        crate::services::firewall_rules::change(change, context, allow_restricted, rollback_secs).await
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

/// What was asked of a host firewall.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum FirewallChange {
    Enable { allow_ssh: bool },
    Disable,
    Add { spec: FirewallRuleSpec },
    Remove { fingerprint: String },
}

/// What only the panel knows about the ports a server has to keep reachable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallContext {
    pub server_port: u16,
    pub agent_port: u16,
    /// Whether it is a Swarm manager.
    pub manager: bool,
    /// The cluster's other nodes, and those no address is known for.
    pub peers: Vec<IpAddr>,
    pub unknown_peers: Vec<String>,
    /// The panel's own port, when it runs on this server.
    pub panel_port: Option<u16>,
    /// Whether the proxy serves ports 80 and 443 here.
    pub proxy: bool,
}

/// Why nothing on the host was changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", content = "detail", rename_all = "snake_case")]
pub enum FirewallRefusal {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FirewallChangeOutcome {
    Refused {
        refusal: FirewallRefusal,
    },
    Applied {
        detail: String,
        warnings: Vec<String>,
        error: Option<String>,
        /// The firewall was turned on behind a rollback timer that is still running.
        armed: bool,
    },
}
