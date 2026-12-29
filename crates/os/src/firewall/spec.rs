use ipnet::IpNet;

use super::NetworkProtocol;

/// A port or an inclusive port range; never port 0, and a range always ascends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PortSpec {
    Single(u16),
    Range(u16, u16),
}

impl PortSpec {
    pub fn single(port: u16) -> Option<Self> {
        (port != 0).then_some(Self::Single(port))
    }

    pub fn range(from: u16, to: u16) -> Option<Self> {
        (from != 0 && from < to).then_some(Self::Range(from, to))
    }

    pub fn bounds(self) -> (u16, u16) {
        match self {
            Self::Single(port) => (port, port),
            Self::Range(from, to) => (from, to),
        }
    }

    /// ufw writes a range as `a:b`.
    pub fn ufw(self) -> String {
        match self {
            Self::Single(port) => port.to_string(),
            Self::Range(from, to) => format!("{from}:{to}"),
        }
    }

    /// firewalld writes a range as `a-b`.
    pub fn firewalld(self) -> String {
        match self {
            Self::Single(port) => port.to_string(),
            Self::Range(from, to) => format!("{from}-{to}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RuleAction {
    Allow,
    Deny,
    Reject,
    /// ufw's rate-limited allow.
    Limit,
}

impl RuleAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Reject => "reject",
            Self::Limit => "limit",
        }
    }

    pub const fn lets_in(self) -> bool {
        matches!(self, Self::Allow | Self::Limit)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RuleSource {
    Any,
    Cidr(IpNet),
}

impl RuleSource {
    /// A CIDR or a bare address; `/0` is every address of its family.
    pub fn parse(text: &str) -> Option<Self> {
        let net = text
            .parse::<IpNet>()
            .ok()
            .or_else(|| text.parse::<std::net::IpAddr>().ok().map(IpNet::from))?;
        Some(Self::Cidr(net))
    }

    fn arg(net: IpNet) -> String {
        if net.prefix_len() == net.max_prefix_len() {
            net.addr().to_string()
        } else {
            net.trunc().to_string()
        }
    }

    pub fn text(self) -> Option<String> {
        match self {
            Self::Any => None,
            Self::Cidr(net) => Some(Self::arg(net)),
        }
    }
}

/// Why the panel opened a port, as ufw shows it beside the rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RuleComment {
    Ssh,
    AgentLink,
    SwarmManagement,
    SwarmDiscovery,
    SwarmOverlay,
}

impl RuleComment {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::AgentLink => "OpenOxide agent (iroh UDP)",
            Self::SwarmManagement => "Docker Swarm management",
            Self::SwarmDiscovery => "Docker Swarm discovery",
            Self::SwarmOverlay => "Docker Swarm overlay (VXLAN)",
        }
    }
}

/// One firewall rule. `port: None` means every port, which needs a source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FirewallRuleSpec {
    pub action: RuleAction,
    pub port: Option<PortSpec>,
    pub protocol: Option<NetworkProtocol>,
    pub source: RuleSource,
}

impl FirewallRuleSpec {
    /// Neither backend takes a port range without a protocol, or a rule that matches everything.
    pub fn is_valid(&self) -> bool {
        match self.port {
            Some(PortSpec::Range(..)) => self.protocol.is_some(),
            Some(PortSpec::Single(_)) => true,
            None => self.protocol.is_none() && self.source != RuleSource::Any,
        }
    }

    /// `8080/tcp`, `6000:6007/udp` or `22`; `None` for a rule without a port.
    pub fn ufw_target(&self) -> Option<String> {
        self.port.map(|port| match self.protocol {
            Some(protocol) => format!("{}/{}", port.ufw(), protocol.as_str()),
            None => port.ufw(),
        })
    }

    /// The words after `ufw`, starting with the action.
    pub fn ufw_args(&self) -> Vec<String> {
        let mut args = vec![self.action.as_str().to_string()];
        match self.source.text() {
            None => args.extend(self.ufw_target()),
            Some(source) => {
                if let Some(protocol) = self.protocol {
                    args.extend(["proto".to_string(), protocol.as_str().to_string()]);
                }
                args.extend(["from".to_string(), source]);
                if let Some(port) = self.port {
                    args.extend(["to".into(), "any".into(), "port".into(), port.ufw()]);
                }
            }
        }
        args
    }
}
