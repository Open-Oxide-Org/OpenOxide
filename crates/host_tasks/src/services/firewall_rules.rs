//! One rule change decided where the firewall is: read it, refuse what would cut somebody off, apply
//! it. What the panel knows, such as the cluster's other nodes, travels in the request.

use std::net::IpAddr;

use os::docker::core::types::{GOSSIP_PORT, MANAGER_PORT, OVERLAY_PORT};
use os::exec::{CommandExecutor, ExecResult};
use os::firewall::{
    FirewallProbe, FirewallRuleSpec, FirewalldProbe, NetworkProtocol, PortSpec, RuleAction, RuleComment, RuleSource,
    probe,
};
use os::network::listening::{SocketProtocol, parse_sockets};
use os::system::sshd;

use super::firewall_guard::{self, Change, PortPurpose, Refusal, RequiredPort, Verdict};
use super::firewall_model::{
    FirewallKind, FirewallModel, IncomingPolicy, ModelRule, Removal, RuleKind, UfwRule, Zone, parse_ufw_added,
    parse_ufw_default, parse_zone,
};
use crate::prelude::*;
use crate::tasks::firewall::{
    FirewallBackendKind, FirewallChange, FirewallChangeOutcome, FirewallContext, FirewallEdit, FirewallRefusal,
    OpenRule,
};

/// What a host firewall's answers mean.
pub struct RuleSet {
    pub model: FirewallModel,
    /// Where new firewalld rules go; empty for ufw.
    pub default_zone: String,
    pub sshd_ports: Vec<u16>,
    pub both_active: bool,
    pub default_incoming: Option<IncomingPolicy>,
    /// ufw's rules as it lists them.
    pub ufw: Vec<UfwRule>,
    /// The listing of a firewall that has no rule table.
    pub lines: Vec<String>,
    pub removable: Vec<(String, RuleKind, String, Removal)>,
}

impl RuleSet {
    pub fn from_probe(probe: FirewallProbe) -> Self {
        let ufw_active = probe
            .ufw_status
            .as_deref()
            .is_some_and(|status| status.contains("Status: active"));
        let mut rules = Self {
            model: FirewallModel {
                kind: FirewallKind::None,
                active: false,
                zones: Vec::new(),
            },
            default_zone: String::new(),
            sshd_ports: probe.sshd_config.as_deref().map_or_else(Vec::new, sshd::parse_ports),
            both_active: ufw_active && probe.firewalld_active,
            default_incoming: None,
            ufw: Vec::new(),
            lines: Vec::new(),
            removable: Vec::new(),
        };
        if let (Some(status), Some(added)) = (&probe.ufw_status, &probe.ufw_added) {
            rules.read_ufw(status, added);
        } else if let Some(firewalld) = probe.firewalld {
            rules.read_firewalld(firewalld, probe.firewalld_active);
        } else if let Some(listing) = probe.iptables {
            rules.model.kind = FirewallKind::Iptables;
            rules.model.active = true;
            rules.lines = non_empty_lines(&listing);
        }
        rules
    }

    fn read_ufw(&mut self, status: &str, added: &str) {
        let default = parse_ufw_default(status);
        self.ufw = parse_ufw_added(added);
        self.removable = self
            .ufw
            .iter()
            .filter_map(|rule| rule.spec.map(Removal::Ufw))
            .map(|removal| (String::new(), RuleKind::Port, String::new(), removal))
            .collect();
        self.model = FirewallModel {
            kind: FirewallKind::Ufw,
            active: status.contains("Status: active"),
            zones: vec![Zone {
                name: String::new(),
                // Unknown while inactive: assume the strictest.
                default: default.unwrap_or(IncomingPolicy::Deny),
                entries: self.ufw.iter().map(|rule| rule.entry.clone()).collect(),
                source_only: false,
            }],
        };
        self.default_incoming = default;
    }

    fn read_firewalld(&mut self, probe: FirewalldProbe, running: bool) {
        let default_zone = probe.default_zone;
        let mut zones = Vec::new();
        for (name, listing) in probe.zones {
            let parsed = parse_zone(&name, &listing, name == default_zone);
            self.lines.extend(non_empty_lines(&listing));
            self.removable.extend(
                parsed
                    .removable
                    .into_iter()
                    .map(|(kind, value, removal)| (name.clone(), kind, value, removal)),
            );
            zones.push(parsed.zone);
        }

        self.default_incoming = zones.first().map(|zone: &Zone| zone.default);
        self.model = FirewallModel {
            kind: FirewallKind::Firewalld,
            active: running,
            zones,
        };
        self.default_zone = default_zone;
    }

    pub fn read_only_reason(&self) -> Option<String> {
        match self.model.kind {
            _ if self.both_active => {
                Some("ufw and firewalld are both running. Turn one of them off on the host.".into())
            }
            FirewallKind::Iptables => Some("The panel does not edit raw iptables rules.".into()),
            FirewallKind::None => Some("This server has no host firewall the panel can manage.".into()),
            FirewallKind::Ufw | FirewallKind::Firewalld => None,
        }
    }

    pub fn has_rules(&self) -> bool {
        !self.ufw.is_empty()
    }

    pub fn removal(&self, fingerprint: &str) -> Option<Removal> {
        self.removable
            .iter()
            .map(|(.., removal)| removal)
            .find(|removal| removal.fingerprint() == fingerprint)
            .cloned()
    }
}

fn non_empty_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn need(port: u16, protocol: NetworkProtocol, purpose: PortPurpose) -> RequiredPort {
    RequiredPort {
        port,
        protocol,
        purpose,
        source: RuleSource::Any,
    }
}

/// SSH, the port hosts dial the panel on, and Swarm's ports towards the other nodes of a cluster.
/// A cluster of one talks to itself over loopback and needs none.
pub fn protected_ports(
    sshd_ports: &[u16],
    server_port: Option<u16>,
    agent_port: u16,
    manager: bool,
    peers: &[IpAddr],
) -> Vec<RequiredPort> {
    let mut ssh = sshd_ports.to_vec();
    ssh.extend(server_port);
    ssh.sort_unstable();
    ssh.dedup();
    let mut ports: Vec<RequiredPort> = ssh
        .into_iter()
        .map(|port| need(port, NetworkProtocol::Tcp, PortPurpose::Ssh))
        .collect();
    ports.push(need(agent_port, NetworkProtocol::Udp, PortPurpose::AgentLink));

    let manager = manager.then_some((MANAGER_PORT, NetworkProtocol::Tcp));
    let swarm = manager.into_iter().chain([
        (GOSSIP_PORT, NetworkProtocol::Tcp),
        (GOSSIP_PORT, NetworkProtocol::Udp),
        (OVERLAY_PORT, NetworkProtocol::Udp),
    ]);
    for (port, protocol) in swarm {
        ports.extend(peers.iter().map(|&address| RequiredPort {
            source: RuleSource::Cidr(address.into()),
            ..need(port, protocol, PortPurpose::Swarm)
        }));
    }
    ports
}

/// The protected ports, plus what else the server serves.
fn required_ports(
    context: &FirewallContext,
    rules: &RuleSet,
    listening_tcp: &[u16],
) -> Result<Vec<RequiredPort>, String> {
    // Refuses a change when nothing shows where SSH listens.
    firewall_guard::ssh_ports(&rules.sshd_ports, context.server_port, listening_tcp)?;
    let mut required = protected_ports(
        &rules.sshd_ports,
        Some(context.server_port),
        context.agent_port,
        context.manager,
        &context.peers,
    );
    let tcp = |port, purpose| need(port, NetworkProtocol::Tcp, purpose);
    required.extend(context.panel_port.map(|port| tcp(port, PortPurpose::Panel)));
    if context.proxy {
        required.extend([tcp(80, PortPurpose::Proxy), tcp(443, PortPurpose::Proxy)]);
    }
    Ok(required)
}

enum Step {
    Enable(Vec<OpenRule>),
    Edit(FirewallEdit),
}

type Plan = (Step, Vec<Change>, String);

fn plan(rules: &RuleSet, change: FirewallChange, required: &[RequiredPort]) -> Result<Plan, FirewallRefusal> {
    let model = &rules.model;
    match change {
        FirewallChange::Disable => Ok((
            Step::Edit(FirewallEdit::Disable),
            vec![Change::Disable],
            "firewall disabled".into(),
        )),
        FirewallChange::Enable { allow_ssh } => {
            if model.active {
                return Err(FirewallRefusal::NoChange("The firewall is already enabled.".into()));
            }
            // Protected ports are opened unasked; `allow_ssh` adds the panel's own.
            let open: Vec<OpenRule> = required
                .iter()
                .filter(|need| need.purpose.is_protected() || (allow_ssh && need.purpose.is_essential()))
                // Only what the current rules leave shut.
                .filter(|need| shut(rules, need))
                .filter_map(|need| {
                    Some(OpenRule {
                        spec: inbound(need.port, need.protocol, need.source)?,
                        comment: comment(need),
                    })
                })
                .collect();
            let mut changes: Vec<Change> = open.iter().map(|rule| add_change(rules, &rule.spec)).collect();
            changes.push(Change::Enable);
            let detail = open.iter().fold("firewall enabled".to_string(), |detail, rule| {
                format!("{detail}, {}", describe_rule(&rule.spec))
            });
            Ok((Step::Enable(open), changes, detail))
        }
        FirewallChange::Add { spec } => {
            if !spec.is_valid() {
                return Err(FirewallRefusal::Invalid("A port range needs a protocol.".into()));
            }
            if model.kind == FirewallKind::Firewalld {
                if !model.active {
                    return Err(FirewallRefusal::ReadOnly(
                        "Start firewalld before editing its rules.".into(),
                    ));
                }
                if spec.protocol.is_none() {
                    return Err(FirewallRefusal::Invalid(
                        "firewalld needs a protocol: TCP or UDP.".into(),
                    ));
                }
            }
            let detail = describe_rule(&spec);
            let changes = vec![add_change(rules, &spec)];
            let edit = FirewallEdit::Add {
                spec,
                has_rules: rules.has_rules(),
            };
            Ok((Step::Edit(edit), changes, detail))
        }
        FirewallChange::Remove { fingerprint } => {
            if model.kind == FirewallKind::Firewalld && !model.active {
                return Err(FirewallRefusal::ReadOnly(
                    "Start firewalld before editing its rules.".into(),
                ));
            }
            let removal = rules.removal(&fingerprint).ok_or(FirewallRefusal::RulesChanged)?;
            let (zone, entry) = removal.model_entry();
            let change = Change::Remove {
                zone: zone.to_string(),
                entry,
            };
            let detail = format!("removed {}", describe_removal(&removal));
            Ok((Step::Edit(removal_edit(removal)), vec![change], detail))
        }
    }
}

pub fn removal_edit(removal: Removal) -> FirewallEdit {
    match removal {
        Removal::Ufw(spec) => FirewallEdit::DeleteUfw { spec },
        Removal::Port { zone, port, protocol } => FirewallEdit::RemovePort { zone, port, protocol },
        Removal::Service { zone, name } => FirewallEdit::RemoveService { zone, name },
        Removal::Rich { zone, rule } => FirewallEdit::RemoveRich { zone, rule },
    }
}

/// Whether the current rules leave this essential port closed once the firewall is on.
fn shut(rules: &RuleSet, need: &RequiredPort) -> bool {
    matches!(
        firewall_guard::check(&rules.model, &[Change::Enable], &[*need]),
        Verdict::Refused(Refusal::LocksOut(_))
    )
}

fn add_change(rules: &RuleSet, spec: &FirewallRuleSpec) -> Change {
    Change::Add {
        zone: rules.default_zone.clone(),
        rule: ModelRule::from(spec),
    }
}

/// `allow 443/tcp from any`.
pub fn describe_rule(spec: &FirewallRuleSpec) -> String {
    let target = spec.ufw_target().unwrap_or_else(|| "any port".into());
    let source = spec.source.text().unwrap_or_else(|| "any".into());
    format!("{} {target} from {source}", spec.action.as_str())
}

fn describe_removal(removal: &Removal) -> String {
    match removal {
        Removal::Ufw(spec) => describe_rule(spec),
        Removal::Port { zone, port, protocol } => {
            format!("port {}/{} from zone {zone}", port.firewalld(), protocol.as_str())
        }
        Removal::Service { zone, name } => format!("service {name} from zone {zone}"),
        Removal::Rich { zone, rule } => format!("`{}` from zone {zone}", rule.as_str()),
    }
}

fn comment(need: &RequiredPort) -> Option<RuleComment> {
    match need.purpose {
        PortPurpose::Ssh => Some(RuleComment::Ssh),
        PortPurpose::AgentLink => Some(RuleComment::AgentLink),
        PortPurpose::Swarm => match need.port {
            MANAGER_PORT => Some(RuleComment::SwarmManagement),
            GOSSIP_PORT => Some(RuleComment::SwarmDiscovery),
            OVERLAY_PORT => Some(RuleComment::SwarmOverlay),
            _ => None,
        },
        PortPurpose::Panel | PortPurpose::Proxy => None,
    }
}

/// An allow rule for one port.
pub fn inbound(port: u16, protocol: NetworkProtocol, source: RuleSource) -> Option<FirewallRuleSpec> {
    Some(FirewallRuleSpec {
        action: RuleAction::Allow,
        port: Some(PortSpec::single(port)?),
        protocol: Some(protocol),
        source,
    })
}

/// The firewall, and the TCP ports something listens on.
async fn read(executor: &CommandExecutor) -> ExecResult<(RuleSet, Vec<u16>)> {
    let listening = async {
        // A host that cannot list sockets still has a firewall worth changing.
        OsCli::new(executor)
            .network()
            .listen_ports_with_process()
            .run()
            .await
            .map_or_else(|_| Vec::new(), |output| parse_sockets(&output.stdout))
    };
    let (probed, listening) = tokio::join!(probe(executor), listening);
    let tcp = listening
        .iter()
        .filter(|socket| socket.protocol == SocketProtocol::Tcp)
        .map(|socket| socket.port)
        .collect();
    Ok((RuleSet::from_probe(probed?), tcp))
}

pub(crate) async fn change(
    change: FirewallChange,
    context: Option<FirewallContext>,
    allow_restricted: bool,
    rollback_secs: u64,
) -> Result<FirewallChangeOutcome, String> {
    let executor = ctx::executor();
    emit::step("Reading the firewall");
    let (rules, listening_tcp) = read(&executor).await.host_err()?;
    let decided = decide(&rules, &listening_tcp, change, context, allow_restricted);
    let (step, detail, warnings) = match decided {
        Ok(decided) => decided,
        Err(refusal) => return Ok(FirewallChangeOutcome::Refused { refusal }),
    };
    let backend = match rules.model.kind {
        FirewallKind::Ufw => FirewallBackendKind::Ufw,
        _ => FirewallBackendKind::Firewalld,
    };
    emit::step(format!("Applying: {detail}"));
    let zone = rules.default_zone.clone();
    let (error, armed) = match step {
        Step::Enable(open) => {
            let armed = super::firewall::arm(backend, zone, open, rules.has_rules(), rollback_secs).await;
            let ok = armed.is_ok();
            (armed.err(), ok)
        }
        Step::Edit(edit) => (super::firewall::edit(backend, zone, edit).await.err(), false),
    };
    Ok(FirewallChangeOutcome::Applied {
        detail,
        warnings,
        error,
        armed,
    })
}

type Decided = (Step, String, Vec<String>);

/// What to do about `change`, or why nothing is done.
fn decide(
    rules: &RuleSet,
    listening_tcp: &[u16],
    change: FirewallChange,
    context: Option<FirewallContext>,
    allow_restricted: bool,
) -> Result<Decided, FirewallRefusal> {
    if let Some(reason) = rules.read_only_reason() {
        return Err(FirewallRefusal::ReadOnly(reason));
    }
    if change == FirewallChange::Disable {
        // Turning a firewall off cannot lock anybody out, even on a host whose SSH port is unknown.
        if !rules.model.active {
            return Err(FirewallRefusal::NoChange("The firewall is already disabled.".into()));
        }
        let step = Step::Edit(FirewallEdit::Disable);
        return Ok((step, "firewall disabled".into(), Vec::new()));
    }

    let context = context.ok_or_else(|| FirewallRefusal::Unavailable("The ports to keep open are unknown.".into()))?;
    let required = required_ports(&context, rules, listening_tcp).map_err(FirewallRefusal::Unavailable)?;
    // A node with no known address would be cut off from the cluster.
    if matches!(change, FirewallChange::Enable { .. }) && !context.unknown_peers.is_empty() {
        return Err(FirewallRefusal::Unavailable(format!(
            "The panel does not know the IP address of these Swarm nodes, so enabling the firewall would cut them off: {}.",
            context.unknown_peers.join(", ")
        )));
    }
    let (step, changes, detail) = plan(rules, change, &required)?;
    if firewall_guard::touches_protected(&rules.model, &changes, &required) {
        return Err(FirewallRefusal::Protected);
    }
    match firewall_guard::check(&rules.model, &changes, &required) {
        Verdict::Safe { warnings } => Ok((step, detail, warnings)),
        Verdict::Restricted { ports, warnings } => match allow_restricted {
            true => Ok((step, detail, warnings)),
            false => Err(FirewallRefusal::SshRestricted(ports)),
        },
        Verdict::Refused(Refusal::LocksOut(ports)) => Err(FirewallRefusal::SshNotAllowed(ports)),
        Verdict::Refused(Refusal::UnknownRule(rule)) => Err(FirewallRefusal::UnknownRule(rule)),
    }
}
