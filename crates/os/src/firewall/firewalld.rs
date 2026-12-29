use super::NetworkProtocol;
use super::command::FirewallCommandBuilder;
use super::spec::{FirewallRuleSpec, PortSpec, RuleAction, RuleSource};
use crate::exec::CommandExecutor;

/// `firewall-cmd --state` exits with this when the daemon is stopped.
pub const FIREWALLD_NOT_RUNNING: i32 = 252;

/// A rich rule in firewalld's own syntax, built from a spec or echoed back from a listing.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RichRule(String);

impl RichRule {
    pub fn from_spec(spec: &FirewallRuleSpec) -> Option<Self> {
        let (port, protocol) = (spec.port?, spec.protocol?);
        let verdict = match spec.action {
            RuleAction::Allow => "accept",
            RuleAction::Deny => "drop",
            RuleAction::Reject => "reject",
            RuleAction::Limit => return None,
        };
        let source = match spec.source {
            RuleSource::Any => String::new(),
            RuleSource::Cidr(net) => {
                let family = if net.addr().is_ipv4() { "ipv4" } else { "ipv6" };
                format!(" family=\"{family}\" source address=\"{}\"", spec.source.text()?)
            }
        };
        Some(Self(format!(
            "rule{source} port port=\"{}\" protocol=\"{}\" {verdict}",
            port.firewalld(),
            protocol.as_str()
        )))
    }

    /// A rule exactly as firewalld listed it, for removing it.
    pub fn existing(text: &str) -> Option<Self> {
        text.starts_with("rule ").then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub struct FirewalldCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> FirewalldCli<'a> {
    pub fn state(&self) -> FirewallCommandBuilder<'a> {
        self.live(vec!["--state".into()])
    }
    pub fn default_zone(&self) -> FirewallCommandBuilder<'a> {
        self.live(vec!["--get-default-zone".into()])
    }
    pub fn active_zones(&self) -> FirewallCommandBuilder<'a> {
        self.live(vec!["--get-active-zones".into()])
    }
    pub fn list(&self, zone: &str) -> FirewalldChange<'a> {
        self.change(zone, "--list-all".into())
    }
    pub fn add_port(&self, zone: &str, port: PortSpec, protocol: NetworkProtocol) -> FirewalldChange<'a> {
        self.change(zone, format!("--add-port={}", port_arg(port, protocol)))
    }
    pub fn remove_port(&self, zone: &str, port: PortSpec, protocol: NetworkProtocol) -> FirewalldChange<'a> {
        self.change(zone, format!("--remove-port={}", port_arg(port, protocol)))
    }
    pub fn remove_service(&self, zone: &str, service: &str) -> FirewalldChange<'a> {
        self.change(zone, format!("--remove-service={service}"))
    }
    pub fn add_rich(&self, zone: &str, rule: &RichRule) -> FirewalldChange<'a> {
        self.change(zone, format!("--add-rich-rule={}", rule.as_str()))
    }
    pub fn remove_rich(&self, zone: &str, rule: &RichRule) -> FirewalldChange<'a> {
        self.change(zone, format!("--remove-rich-rule={}", rule.as_str()))
    }

    /// `firewall-offline-cmd` reads and writes the permanent configuration while the daemon is stopped.
    pub fn offline_default_zone(&self) -> FirewallCommandBuilder<'a> {
        self.offline(vec!["--get-default-zone".into()])
    }
    pub fn offline_list(&self, zone: &str) -> FirewallCommandBuilder<'a> {
        self.offline(vec![format!("--zone={zone}"), "--list-all".into()])
    }
    pub fn offline_add_port(
        &self,
        zone: &str,
        port: PortSpec,
        protocol: NetworkProtocol,
    ) -> FirewallCommandBuilder<'a> {
        self.offline(vec![
            format!("--zone={zone}"),
            format!("--add-port={}", port_arg(port, protocol)),
        ])
    }

    pub fn offline_add_rich(&self, zone: &str, rule: &RichRule) -> FirewallCommandBuilder<'a> {
        self.offline(vec![
            format!("--zone={zone}"),
            format!("--add-rich-rule={}", rule.as_str()),
        ])
    }

    fn live(&self, args: Vec<String>) -> FirewallCommandBuilder<'a> {
        FirewallCommandBuilder::new(self.executor, "firewall-cmd", args)
    }
    fn offline(&self, args: Vec<String>) -> FirewallCommandBuilder<'a> {
        FirewallCommandBuilder::new(self.executor, "firewall-offline-cmd", args)
    }
    fn change(&self, zone: &str, operation: String) -> FirewalldChange<'a> {
        FirewalldChange(self.live(vec![format!("--zone={zone}"), operation]))
    }
}

fn port_arg(port: PortSpec, protocol: NetworkProtocol) -> String {
    format!("{}/{}", port.firewalld(), protocol.as_str())
}

/// A zone operation, on the running firewall unless made permanent.
pub struct FirewalldChange<'a>(FirewallCommandBuilder<'a>);

impl<'a> FirewalldChange<'a> {
    pub fn permanent(self, permanent: bool) -> FirewallCommandBuilder<'a> {
        if permanent {
            self.0.leading("--permanent")
        } else {
            self.0
        }
    }
}
