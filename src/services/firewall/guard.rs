//! Simulates a firewall change and says whether SSH, and the panel's own ports, survive it.
//! No I/O: everything it knows is in its arguments.

use os::firewall::{NetworkProtocol, RuleSource};

use crate::services::firewall::model::{Entry, FirewallKind, FirewallModel, IncomingPolicy, ModelRule, Zone};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortPurpose {
    Ssh,
    Panel,
    AgentLink,
    Proxy,
    Swarm,
}

impl PortPurpose {
    /// Losing one of these cuts the panel or the cluster off; losing another only breaks a service.
    pub fn is_essential(self) -> bool {
        matches!(self, Self::Ssh | Self::Panel | Self::AgentLink | Self::Swarm)
    }

    /// System ports whose rules the panel will not remove or block, and always opens on enable.
    pub fn is_protected(self) -> bool {
        matches!(self, Self::Ssh | Self::AgentLink | Self::Swarm)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Panel => "the panel",
            Self::AgentLink => "the agent link",
            Self::Proxy => "the proxy",
            Self::Swarm => "Swarm",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequiredPort {
    pub port: u16,
    pub protocol: NetworkProtocol,
    pub purpose: PortPurpose,
    /// Who has to get in: `Any` for everyone, or one address such as another Swarm node.
    pub source: RuleSource,
}

/// The ports the host's `sshd` must stay reachable on. `sshd_ports` is what `sshd -T` reported;
/// without it the port the panel connects to has to be seen listening, or nothing is verifiable.
pub fn ssh_ports(sshd_ports: &[u16], server_port: u16, listening_tcp: &[u16]) -> Result<Vec<u16>, String> {
    if sshd_ports.is_empty() && !listening_tcp.contains(&server_port) {
        return Err(format!(
            "Cannot verify which port SSH listens on: `sshd -T` gave nothing and nothing listens on {server_port}."
        ));
    }
    let mut ports = sshd_ports.to_vec();
    ports.push(server_port);
    ports.sort_unstable();
    ports.dedup();
    Ok(ports)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Enable,
    Disable,
    Add { zone: String, rule: ModelRule },
    Remove { zone: String, entry: Option<Entry> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The ports that would no longer be reachable.
    LocksOut(Vec<u16>),
    /// A blocking rule the panel cannot evaluate, so it cannot promise anything.
    UnknownRule(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Safe {
        warnings: Vec<String>,
    },
    /// Essential ports stay open for some source addresses only.
    Restricted {
        ports: Vec<u16>,
        warnings: Vec<String>,
    },
    Refused(Refusal),
}

/// Ordered from worst to best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    Closed,
    Restricted,
    Open,
}

pub fn check(current: &FirewallModel, changes: &[Change], required: &[RequiredPort]) -> Verdict {
    // Turning the firewall off only ever opens ports.
    if changes.iter().all(|change| *change == Change::Disable) {
        return Verdict::Safe { warnings: Vec::new() };
    }
    let changed = apply(current, changes);
    let enabling = changes.contains(&Change::Enable);
    let tightens = changes.iter().any(|change| match change {
        Change::Enable | Change::Remove { .. } => true,
        Change::Add { rule, .. } => !rule.action.lets_in(),
        Change::Disable => false,
    });
    if tightens && let Some(text) = opaque_block(&changed) {
        return Verdict::Refused(Refusal::UnknownRule(text));
    }

    let (mut closed, mut restricted, mut warnings) = (Vec::new(), Vec::new(), Vec::new());
    for need in required {
        let before = reach(current, need);
        let after = reach(&changed, need);
        let blocks_it = changes.iter().any(|change| {
            matches!(change, Change::Add { rule, .. }
                if !rule.action.lets_in() && rule.covers(need.port, need.protocol) && concerns(rule, need))
        });
        let lost = after == Reach::Closed && (enabling || blocks_it || before != Reach::Closed);
        if !need.purpose.is_essential() {
            if lost {
                warnings.push(format!(
                    "{}/{} for {} is not allowed in.",
                    need.port,
                    need.protocol.as_str(),
                    need.purpose.label()
                ));
            }
        } else if lost {
            closed.push(need.port);
        // Cluster ports are meant to be narrowed to the other nodes.
        } else if after == Reach::Restricted
            && need.purpose != PortPurpose::Swarm
            && (enabling || before == Reach::Open)
        {
            restricted.push(need.port);
        }
    }

    for ports in [&mut closed, &mut restricted] {
        ports.sort_unstable();
        ports.dedup();
    }
    if !closed.is_empty() {
        Verdict::Refused(Refusal::LocksOut(closed))
    } else if !restricted.is_empty() {
        Verdict::Restricted {
            ports: restricted,
            warnings,
        }
    } else {
        Verdict::Safe { warnings }
    }
}

/// Whether this rule is one that keeps a protected port open: the plain allow for it, or any rule
/// whose removal would leave the port harder to reach.
pub fn holds_open(model: &FirewallModel, zone: &str, entry: &Entry, required: &[RequiredPort]) -> bool {
    let Entry::Rule(rule) = entry else {
        return false;
    };
    if !rule.action.lets_in() {
        return false;
    }
    let without = apply(
        model,
        &[Change::Remove {
            zone: zone.to_string(),
            entry: Some(entry.clone()),
        }],
    );
    required.iter().filter(|need| need.purpose.is_protected()).any(|need| {
        let names_it = rule.source == need.source && rule.ports.as_deref() == Some(&[(need.port, need.port)][..]);
        rule.covers(need.port, need.protocol) && (names_it || reach(&without, need) < reach(model, need))
    })
}

/// Whether any of `changes` removes a protected port's rule or blocks the port.
pub fn touches_protected(current: &FirewallModel, changes: &[Change], required: &[RequiredPort]) -> bool {
    changes.iter().any(|change| match change {
        Change::Add { rule, .. } => {
            !rule.action.lets_in()
                && required.iter().any(|need| {
                    need.purpose.is_protected() && rule.covers(need.port, need.protocol) && concerns(rule, need)
                })
        }
        Change::Remove {
            zone,
            entry: Some(entry),
        } => holds_open(current, zone, entry, required),
        _ => false,
    })
}

fn apply(current: &FirewallModel, changes: &[Change]) -> FirewallModel {
    let mut model = current.clone();
    for change in changes {
        match change {
            Change::Enable => model.active = true,
            Change::Disable => model.active = false,
            Change::Add { zone, rule } => {
                let first_match = model.kind == FirewallKind::Ufw;
                if let Some(zone) = zone_mut(&mut model, zone) {
                    let entry = Entry::Rule(rule.clone());
                    // ufw rules are prepended; firewalld weighs a block before any accept.
                    if first_match || !rule.action.lets_in() {
                        zone.entries.insert(0, entry);
                    } else {
                        zone.entries.push(entry);
                    }
                }
            }
            Change::Remove { zone, entry } => {
                if let (Some(zone), Some(entry)) = (zone_mut(&mut model, zone), entry)
                    && let Some(index) = zone.entries.iter().position(|own| own == entry)
                {
                    zone.entries.remove(index);
                }
            }
        }
    }
    model
}

fn zone_mut<'a>(model: &'a mut FirewallModel, name: &str) -> Option<&'a mut Zone> {
    model.zones.iter_mut().find(|zone| zone.name == name)
}

fn opaque_block(model: &FirewallModel) -> Option<String> {
    model
        .zones
        .iter()
        .flat_map(|zone| &zone.entries)
        .find_map(|entry| match entry {
            Entry::Opaque { action, text } if !action.lets_in() => Some(text.clone()),
            _ => None,
        })
}

/// The worst of every zone: a port has to get through wherever traffic may arrive.
fn reach(model: &FirewallModel, need: &RequiredPort) -> Reach {
    model
        .zones
        .iter()
        .map(|zone| {
            let reach = zone_reach(zone, need);
            if zone.source_only {
                reach.max(Reach::Restricted)
            } else {
                reach
            }
        })
        .min()
        .unwrap_or(Reach::Closed)
}

/// Whether the rule says anything about the addresses that need the port.
fn concerns(rule: &ModelRule, need: &RequiredPort) -> bool {
    match (rule.source, need.source) {
        (RuleSource::Cidr(net), RuleSource::Cidr(wanted)) => {
            net.prefix_len() == 0 || net.contains(&wanted) || wanted.contains(&net)
        }
        _ => true,
    }
}

/// First match wins; a rule for some sources only narrows who is left for the rules after it.
fn zone_reach(zone: &Zone, need: &RequiredPort) -> Reach {
    let (mut some_allowed, mut some_blocked) = (false, false);
    let rules = zone.entries.iter().filter_map(|entry| match entry {
        Entry::Rule(rule) if rule.covers(need.port, need.protocol) => Some(rule),
        _ => None,
    });
    for rule in rules.filter(|rule| concerns(rule, need)) {
        let everyone = match (rule.source, need.source) {
            (RuleSource::Any, _) => true,
            (RuleSource::Cidr(net), RuleSource::Any) => net.prefix_len() == 0,
            (RuleSource::Cidr(net), RuleSource::Cidr(wanted)) => net.prefix_len() == 0 || net.contains(&wanted),
        };
        match (everyone, rule.action.lets_in()) {
            (true, true) if some_blocked => return Reach::Restricted,
            (true, true) => return Reach::Open,
            (true, false) if some_allowed => return Reach::Restricted,
            (true, false) => return Reach::Closed,
            (false, true) => some_allowed = true,
            (false, false) => some_blocked = true,
        }
    }
    match zone.default {
        IncomingPolicy::Allow if some_blocked => Reach::Restricted,
        IncomingPolicy::Allow => Reach::Open,
        IncomingPolicy::Deny if some_allowed => Reach::Restricted,
        IncomingPolicy::Deny => Reach::Closed,
    }
}
