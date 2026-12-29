use laravel::http::StatusCode;
use laravel::prelude::*;
use laravel::validation::{Field, RuleError, ValidationRule};
use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RuleAction, RuleSource};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::http::dto::errors::ApiError;
use crate::services::server::inspection::PortProtocol;

/// What a new rule can do; `reject` and `limit` are only ever read from a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum RuleChoice {
    Allow,
    Deny,
}

/// An IP address or a CIDR block.
pub struct AddressBlock;

impl ValidationRule for AddressBlock {
    async fn validate(&self, field: &Field<'_>) -> Result<(), RuleError> {
        let text = field.value.and_then(|value| value.as_str()).unwrap_or_default();
        match RuleSource::parse(text) {
            Some(_) => Ok(()),
            None => Err(field.reject("Enter an IP address or a CIDR block such as 10.0.0.0/8.")),
        }
    }
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdateFirewall {
    pub enabled: bool,
    /// Also opens the SSH ports the current rules leave shut.
    #[serde(default)]
    pub allow_ssh: bool,
    #[serde(default)]
    pub acknowledge_restricted_ssh: bool,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StoreFirewallRule {
    pub action: RuleChoice,
    #[validate(required)]
    pub port: u16,
    pub port_end: Option<u16>,
    pub protocol: Option<PortProtocol>,
    #[validate(AddressBlock)]
    pub source: Option<String>,
    #[serde(default)]
    pub acknowledge_restricted_ssh: bool,
}

impl StoreFirewallRule {
    pub fn spec(&self) -> laravel::Result<FirewallRuleSpec> {
        let invalid = |field: &str, message: &str| ApiError::fields(message, json!({ field: [message] }));
        let port = match self.port_end {
            None => PortSpec::single(self.port).ok_or_else(|| invalid("port", "Ports start at 1."))?,
            Some(end) => PortSpec::range(self.port, end)
                .ok_or_else(|| invalid("port_end", "The range must end above its first port."))?,
        };
        let protocol = self.protocol.map(|protocol| match protocol {
            PortProtocol::Tcp => NetworkProtocol::Tcp,
            PortProtocol::Udp => NetworkProtocol::Udp,
        });
        let source = match self.source.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
            None => RuleSource::Any,
            Some(text) => RuleSource::parse(text).ok_or_else(|| invalid("source", "That is not an address."))?,
        };
        let spec = FirewallRuleSpec {
            action: match self.action {
                RuleChoice::Allow => RuleAction::Allow,
                RuleChoice::Deny => RuleAction::Deny,
            },
            port: Some(port),
            protocol,
            source,
        };
        if !spec.is_valid() {
            return Err(invalid("protocol", "A port range needs a protocol."));
        }
        Ok(spec)
    }
}

#[laravel::query]
pub struct RemoveFirewallRule {
    pub acknowledge_restricted_ssh: Option<bool>,
}

/// The status and error code each refusal answers with.
pub fn refusal_code(refused: &crate::services::firewall::control::Refused) -> (StatusCode, &'static str) {
    use crate::services::firewall::control::Refused;

    let code = match refused {
        Refused::Busy => "server_busy",
        Refused::Unavailable(_) => "firewall_unavailable",
        Refused::ReadOnly(_) => "firewall_read_only",
        Refused::NoChange(_) => "no_change",
        Refused::Invalid(_) => return (StatusCode::UNPROCESSABLE_ENTITY, "invalid_rule"),
        Refused::RulesChanged => "rules_changed",
        Refused::Protected => "protected_port",
        Refused::SshNotAllowed(_) => "ssh_not_allowed",
        Refused::SshRestricted(_) => "ssh_restricted",
        Refused::UnknownRule(_) => "unknown_rule",
    };
    (StatusCode::CONFLICT, code)
}
