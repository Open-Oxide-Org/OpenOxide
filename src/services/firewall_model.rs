//! What a host firewall's own listings say, as rules the panel can simulate and delete.

use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RichRule, RuleAction, RuleSource};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallKind {
    Ufw,
    Firewalld,
    Iptables,
    None,
}

/// What happens to an incoming packet no rule names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IncomingPolicy {
    Allow,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRule {
    pub action: RuleAction,
    /// Inclusive ranges; `None` is every port.
    pub ports: Option<Vec<(u16, u16)>>,
    pub protocol: Option<NetworkProtocol>,
    pub source: RuleSource,
}

impl ModelRule {
    pub fn covers(&self, port: u16, protocol: NetworkProtocol) -> bool {
        self.protocol.is_none_or(|own| own == protocol)
            && self
                .ports
                .as_ref()
                .is_none_or(|ranges| ranges.iter().any(|&(from, to)| (from..=to).contains(&port)))
    }
}

impl From<&FirewallRuleSpec> for ModelRule {
    fn from(spec: &FirewallRuleSpec) -> Self {
        Self {
            action: spec.action,
            ports: spec.port.map(|port| vec![port.bounds()]),
            protocol: spec.protocol,
            source: spec.source,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Rule(ModelRule),
    /// A rule the panel cannot evaluate, kept as the host wrote it.
    Opaque {
        action: RuleAction,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    /// Empty for ufw, which has no zones.
    pub name: String,
    pub default: IncomingPolicy,
    pub entries: Vec<Entry>,
    /// Bound to source addresses only, so it decides for those and nobody else.
    pub source_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirewallModel {
    pub kind: FirewallKind,
    pub active: bool,
    pub zones: Vec<Zone>,
}

/// How to take one listed rule away again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Removal {
    Ufw(FirewallRuleSpec),
    Port {
        zone: String,
        port: PortSpec,
        protocol: NetworkProtocol,
    },
    Service {
        zone: String,
        name: String,
    },
    Rich {
        zone: String,
        rule: RichRule,
    },
}

impl Removal {
    /// Names the rule by everything it says, so a changed list never deletes its neighbour.
    pub fn fingerprint(&self) -> String {
        let text = match self {
            Self::Ufw(spec) => format!("ufw {}", spec.ufw_args().join(" ")),
            Self::Port { zone, port, protocol } => {
                format!("{zone} port {}/{}", port.firewalld(), protocol.as_str())
            }
            Self::Service { zone, name } => format!("{zone} service {name}"),
            Self::Rich { zone, rule } => format!("{zone} rich {}", rule.as_str()),
        };
        Sha256::digest(text.as_bytes())
            .iter()
            .take(12)
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// The zone and the model entry that disappear with this rule.
    pub fn model_entry(&self) -> (&str, Option<Entry>) {
        match self {
            Self::Ufw(spec) => ("", Some(Entry::Rule(spec.into()))),
            Self::Port { zone, port, protocol } => (
                zone,
                Some(Entry::Rule(allow_from_anywhere(port.bounds(), Some(*protocol)))),
            ),
            Self::Service { zone, name } => (zone, service_entry(name)),
            Self::Rich { zone, rule } => (zone, rich_entry(rule.as_str()).map(|(_, entry)| entry)),
        }
    }
}

fn allow_from_anywhere(range: (u16, u16), protocol: Option<NetworkProtocol>) -> ModelRule {
    ModelRule {
        action: RuleAction::Allow,
        ports: Some(vec![range]),
        protocol,
        source: RuleSource::Any,
    }
}

/// The ports the panel knows a service name opens; any other name grants nothing in the model.
fn service_port(name: &str) -> Option<u16> {
    match name {
        "ssh" => Some(22),
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

fn service_entry(name: &str) -> Option<Entry> {
    service_port(name).map(|port| Entry::Rule(allow_from_anywhere((port, port), Some(NetworkProtocol::Tcp))))
}

// ---- ufw -------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UfwRule {
    /// The port or application, as the rule table shows it.
    pub to: String,
    pub action: RuleAction,
    pub from: String,
    pub comment: Option<String>,
    pub entry: Entry,
    /// Present when the panel can write the rule's exact words again to delete it.
    pub spec: Option<FirewallRuleSpec>,
}

/// The default incoming policy in `ufw status verbose`; an inactive ufw does not print one.
pub fn parse_ufw_default(status: &str) -> Option<IncomingPolicy> {
    let line = status.lines().find_map(|line| line.strip_prefix("Default:"))?;
    let incoming = line.split(',').find(|part| part.contains("(incoming)"))?;
    Some(if incoming.trim().starts_with("allow") {
        IncomingPolicy::Allow
    } else {
        IncomingPolicy::Deny
    })
}

/// The incoming rules of `ufw show added`, in the order ufw evaluates them.
pub fn parse_ufw_added(output: &str) -> Vec<UfwRule> {
    output
        .lines()
        .filter_map(|line| parse_ufw_rule(line.trim().strip_prefix("ufw ")?))
        .collect()
}

fn parse_ufw_rule(text: &str) -> Option<UfwRule> {
    let (text, comment) = match text.split_once(" comment ") {
        Some((rule, comment)) => (rule, Some(comment.trim().trim_matches('\'').to_string())),
        None => (text, None),
    };
    let mut words: Vec<&str> = text.split_whitespace().collect();
    // Forwarded traffic never reaches the host's own services.
    if words.first() == Some(&"route") {
        return None;
    }
    let verb = words.first().copied()?;
    let action = match verb {
        "allow" => RuleAction::Allow,
        "deny" => RuleAction::Deny,
        "reject" => RuleAction::Reject,
        "limit" => RuleAction::Limit,
        _ => return None,
    };
    words.remove(0);
    match words.first() {
        Some(&"out") => return None,
        Some(&"in") => {
            words.remove(0);
        }
        _ => {}
    }

    let opaque = |words: &[&str]| UfwRule {
        to: words.join(" "),
        action,
        from: String::new(),
        comment: comment.clone(),
        entry: Entry::Opaque {
            action,
            text: text.to_string(),
        },
        spec: None,
    };
    if words
        .iter()
        .any(|word| matches!(*word, "on" | "log" | "log-all" | "app"))
    {
        return Some(opaque(&words));
    }

    let (ports, protocol, source, app) = if let [target] = words[..] {
        if matches!(target, "OpenSSH" | "SSH") {
            (
                Some(vec![(22, 22)]),
                Some(NetworkProtocol::Tcp),
                RuleSource::Any,
                Some(target),
            )
        } else {
            let (ports, protocol) = match target.split_once('/') {
                Some((ports, protocol)) => (ports, Some(protocol)),
                None => (target, None),
            };
            let protocol = match protocol {
                Some(name) => match parse_protocol(name) {
                    Some(protocol) => Some(protocol),
                    None => return Some(opaque(&words)),
                },
                None => None,
            };
            let Some(ports) = parse_port_list(ports) else {
                return Some(opaque(&words));
            };
            (Some(ports), protocol, RuleSource::Any, None)
        }
    } else {
        match parse_ufw_clause(&words) {
            Some((ports, protocol, source)) => (ports, protocol, source, None),
            None => return Some(opaque(&words)),
        }
    };

    let spec = match ports.as_deref() {
        _ if app.is_some() => None,
        None => Some(None),
        Some([(from, to)]) if from == to => PortSpec::single(*from).map(Some),
        Some([(from, to)]) => PortSpec::range(*from, *to).map(Some),
        Some(_) => None,
    }
    .map(|port| FirewallRuleSpec {
        action,
        port,
        protocol,
        source,
    })
    .filter(FirewallRuleSpec::is_valid);
    let to = match (app, &ports) {
        (Some(app), _) => app.to_string(),
        (None, Some(ports)) => {
            let list: Vec<String> = ports
                .iter()
                .map(|&(from, to)| {
                    if from == to {
                        from.to_string()
                    } else {
                        format!("{from}:{to}")
                    }
                })
                .collect();
            match protocol {
                Some(protocol) => format!("{}/{}", list.join(","), protocol.as_str()),
                None => list.join(","),
            }
        }
        (None, None) => "Any".to_string(),
    };

    Some(UfwRule {
        to,
        action,
        from: source.text().unwrap_or_else(|| "Anywhere".to_string()),
        comment,
        entry: Entry::Rule(ModelRule {
            action,
            ports,
            protocol,
            source,
        }),
        spec,
    })
}

type Clause = (Option<Vec<(u16, u16)>>, Option<NetworkProtocol>, RuleSource);

/// `[proto P] from X to any port N`; `None` for anything narrower than that.
fn parse_ufw_clause(words: &[&str]) -> Option<Clause> {
    let (mut ports, mut protocol, mut source) = (None, None, RuleSource::Any);
    let mut after_to = false;
    for pair in words.chunks(2) {
        let [key, value] = pair else { return None };
        match *key {
            "proto" => protocol = Some(parse_protocol(value)?),
            "from" if *value != "any" => source = RuleSource::parse(value)?,
            "from" => {}
            "to" if matches!(*value, "any" | "0.0.0.0/0" | "::/0") => after_to = true,
            "port" if after_to => ports = Some(parse_port_list(value)?),
            _ => return None,
        }
    }
    Some((ports, protocol, source))
}

fn parse_protocol(name: &str) -> Option<NetworkProtocol> {
    match name {
        "tcp" => Some(NetworkProtocol::Tcp),
        "udp" => Some(NetworkProtocol::Udp),
        _ => None,
    }
}

/// `22`, `80,443` or `6000:6007`.
fn parse_port_list(list: &str) -> Option<Vec<(u16, u16)>> {
    list.split(',')
        .map(|item| {
            let (from, to) = item.split_once([':', '-']).unwrap_or((item, item));
            Some((from.parse().ok()?, to.parse().ok()?))
        })
        .collect()
}

// ---- firewalld -------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneListing {
    pub zone: Zone,
    /// Each removable line as the listing names it: `("port", "22/tcp")`.
    pub removable: Vec<(RuleKind, String, Removal)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Port,
    Service,
    Rich,
}

/// The zone names of `firewall-cmd --get-active-zones`.
pub fn parse_active_zones(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// One zone of `--list-all`, from the running firewall or the permanent configuration.
pub fn parse_zone(name: &str, listing: &str, is_default: bool) -> ZoneListing {
    let mut default = IncomingPolicy::Deny;
    let (mut interfaces, mut sources) = (false, false);
    let mut allows = Vec::new();
    let mut early = Vec::new();
    let mut late = Vec::new();
    let mut removable = Vec::new();
    let zone = || name.to_string();

    for line in listing.lines() {
        let trimmed = line.trim();
        if let Some(rule) = RichRule::existing(trimmed) {
            if let Some((priority, entry)) = rich_entry(rule.as_str()) {
                let lets_in = matches!(&entry, Entry::Rule(rule) if rule.action.lets_in());
                match (lets_in, priority > 0) {
                    (true, _) => allows.push(entry),
                    (false, false) => early.push(entry),
                    (false, true) => late.push(entry),
                }
            }
            removable.push((
                RuleKind::Rich,
                rule.as_str().to_string(),
                Removal::Rich { zone: zone(), rule },
            ));
            continue;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let values = value.split_whitespace();
        match key {
            "target" if value.trim() == "ACCEPT" => default = IncomingPolicy::Allow,
            "interfaces" => interfaces = values.count() > 0,
            "sources" => sources = values.count() > 0,
            "services" => {
                for service in values {
                    allows.extend(service_entry(service));
                    removable.push((
                        RuleKind::Service,
                        service.to_string(),
                        Removal::Service {
                            zone: zone(),
                            name: service.to_string(),
                        },
                    ));
                }
            }
            "ports" => {
                for item in values {
                    let Some((range, protocol)) = item.split_once('/') else {
                        continue;
                    };
                    let Some(protocol) = parse_protocol(protocol) else {
                        continue;
                    };
                    let Some(&[(from, to)]) = parse_port_list(range).as_deref() else {
                        continue;
                    };
                    let port = if from == to {
                        PortSpec::single(from)
                    } else {
                        PortSpec::range(from, to)
                    };
                    let Some(port) = port else { continue };
                    allows.push(Entry::Rule(allow_from_anywhere((from, to), Some(protocol))));
                    removable.push((
                        RuleKind::Port,
                        item.to_string(),
                        Removal::Port {
                            zone: zone(),
                            port,
                            protocol,
                        },
                    ));
                }
            }
            _ => {}
        }
    }

    early.extend(allows);
    early.extend(late);
    ZoneListing {
        zone: Zone {
            name: zone(),
            default,
            entries: early,
            source_only: sources && !interfaces && !is_default,
        },
        removable,
    }
}

/// A rich rule's priority and what it does to incoming TCP or UDP; `None` when it decides nothing.
fn rich_entry(text: &str) -> Option<(i32, Entry)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let value = |key: &str| {
        words
            .iter()
            .find_map(|word| word.strip_prefix(key)?.strip_prefix("=\"")?.strip_suffix('"'))
    };
    let action = words.iter().find_map(|word| match *word {
        "accept" => Some(RuleAction::Allow),
        "drop" => Some(RuleAction::Deny),
        "reject" => Some(RuleAction::Reject),
        _ => None,
    })?;
    let priority = value("priority").and_then(|value| value.parse().ok()).unwrap_or(0);
    let has = |element: &str| words.contains(&element);
    // ICMP, NAT and other-protocol rules say nothing about TCP or UDP ports.
    if has("icmp-block") || has("icmp-type") || has("masquerade") || has("forward-port") {
        return None;
    }
    if has("protocol") && !has("port") && !matches!(value("value"), Some("tcp" | "udp")) {
        return None;
    }
    let opaque = Entry::Opaque {
        action,
        text: text.to_string(),
    };
    if has("destination") || has("NOT") || has("not") || has("source-port") || value("mac").is_some() || has("ipset") {
        return Some((priority, opaque));
    }

    let source = match value("address") {
        Some(address) => match RuleSource::parse(address) {
            Some(source) => source,
            None => return Some((priority, opaque)),
        },
        None if has("source") => return Some((priority, opaque)),
        None => RuleSource::Any,
    };
    let (ports, protocol) = if has("port") {
        match (value("port").and_then(parse_port_list), value("protocol")) {
            (Some(ports), Some(name)) => (Some(ports), Some(parse_protocol(name)?)),
            _ => return Some((priority, opaque)),
        }
    } else if has("service") {
        match value("name").and_then(service_port) {
            Some(port) => (Some(vec![(port, port)]), Some(NetworkProtocol::Tcp)),
            None => return Some((priority, opaque)),
        }
    } else {
        (None, value("value").and_then(parse_protocol))
    };

    Some((
        priority,
        Entry::Rule(ModelRule {
            action,
            ports,
            protocol,
            source,
        }),
    ))
}
