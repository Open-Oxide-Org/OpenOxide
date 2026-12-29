//! The lockout guard and the parsers that feed it, with no host involved.

use app::services::firewall::guard::{
    Change, PortPurpose, Refusal, RequiredPort, Verdict, check, holds_open, ssh_ports, touches_protected,
};
use app::services::firewall::model::{
    FirewallKind, FirewallModel, IncomingPolicy, ModelRule, Zone, parse_active_zones, parse_ufw_added,
    parse_ufw_default, parse_zone,
};
use os::firewall::{FirewallRuleSpec, NetworkProtocol, PortSpec, RuleAction, RuleSource};

fn ufw(active: bool, added: &str) -> FirewallModel {
    FirewallModel {
        kind: FirewallKind::Ufw,
        active,
        zones: vec![Zone {
            name: String::new(),
            default: IncomingPolicy::Deny,
            entries: parse_ufw_added(added).into_iter().map(|rule| rule.entry).collect(),
            source_only: false,
        }],
    }
}

fn firewalld(zones: &[(&str, &str, bool)]) -> FirewallModel {
    FirewallModel {
        kind: FirewallKind::Firewalld,
        active: true,
        zones: zones
            .iter()
            .map(|(name, listing, default)| parse_zone(name, listing, *default).zone)
            .collect(),
    }
}

fn need(port: u16, purpose: PortPurpose) -> RequiredPort {
    RequiredPort {
        port,
        protocol: NetworkProtocol::Tcp,
        purpose,
        source: RuleSource::Any,
    }
}

fn ssh(port: u16) -> Vec<RequiredPort> {
    vec![need(port, PortPurpose::Ssh)]
}

fn spec(action: RuleAction, port: PortSpec, source: &str) -> FirewallRuleSpec {
    FirewallRuleSpec {
        action,
        port: Some(port),
        protocol: Some(NetworkProtocol::Tcp),
        source: match source {
            "" => RuleSource::Any,
            source => RuleSource::parse(source).unwrap(),
        },
    }
}

fn add(spec: FirewallRuleSpec) -> Change {
    Change::Add {
        zone: String::new(),
        rule: ModelRule::from(&spec),
    }
}

fn remove(rule: &str) -> Change {
    Change::Remove {
        zone: String::new(),
        entry: parse_ufw_added(rule).pop().map(|rule| rule.entry),
    }
}

fn locks_out(ports: &[u16]) -> Verdict {
    Verdict::Refused(Refusal::LocksOut(ports.to_vec()))
}

fn safe() -> Verdict {
    Verdict::Safe { warnings: Vec::new() }
}

#[test]
fn enabling_needs_an_ssh_rule() {
    let closed = ufw(false, "ufw allow 80/tcp\n");
    assert_eq!(check(&closed, &[Change::Enable], &ssh(22)), locks_out(&[22]));

    for rule in [
        "ufw allow 22/tcp",
        "ufw allow 22",
        "ufw allow OpenSSH",
        "ufw limit 22/tcp",
    ] {
        assert_eq!(check(&ufw(false, rule), &[Change::Enable], &ssh(22)), safe(), "{rule}");
    }
    let opened = [add(spec(RuleAction::Allow, PortSpec::Single(22), "")), Change::Enable];
    assert_eq!(check(&closed, &opened, &ssh(22)), safe());
}

#[test]
fn the_real_sshd_port_counts_not_the_usual_one() {
    let model = ufw(false, "ufw allow 22/tcp\n");

    assert_eq!(check(&model, &[Change::Enable], &ssh(2222)), locks_out(&[2222]));
}

#[test]
fn a_port_behind_nat_keeps_both_ports_required() {
    assert_eq!(ssh_ports(&[22], 2222, &[]).unwrap(), [22, 2222]);
    assert_eq!(ssh_ports(&[], 22, &[22]).unwrap(), [22]);
    assert!(ssh_ports(&[], 2222, &[22]).is_err(), "nothing shows where SSH listens");

    let required = [need(22, PortPurpose::Ssh), need(2222, PortPurpose::Ssh)];
    let model = ufw(false, "ufw allow 2222/tcp\n");
    assert_eq!(check(&model, &[Change::Enable], &required), locks_out(&[22]));
}

#[test]
fn a_deny_that_covers_ssh_is_refused_even_as_a_range() {
    let model = ufw(true, "ufw allow 22/tcp\n");
    let everything = add(spec(RuleAction::Deny, PortSpec::Range(1, 65535), ""));

    assert_eq!(check(&model, &[everything], &ssh(22)), locks_out(&[22]));
    let inactive = ufw(false, "");
    let deny = add(spec(RuleAction::Deny, PortSpec::Single(22), ""));
    assert_eq!(check(&inactive, &[deny], &ssh(22)), locks_out(&[22]));
}

#[test]
fn ufw_stops_at_the_first_match() {
    let denied_first = ufw(false, "ufw deny 22/tcp\nufw allow 22/tcp\n");
    assert_eq!(check(&denied_first, &[Change::Enable], &ssh(22)), locks_out(&[22]));

    let allowed_first = ufw(false, "ufw allow 22/tcp\nufw deny 22/tcp\n");
    assert_eq!(check(&allowed_first, &[Change::Enable], &ssh(22)), safe());
}

#[test]
fn only_the_last_ssh_rule_cannot_be_deleted() {
    let one = ufw(true, "ufw allow 22/tcp\nufw allow 80/tcp\n");
    assert_eq!(check(&one, &[remove("ufw allow 22/tcp")], &ssh(22)), locks_out(&[22]));
    assert_eq!(check(&one, &[remove("ufw allow 80/tcp")], &ssh(22)), safe());

    let two = ufw(true, "ufw allow 22/tcp\nufw allow OpenSSH\n");
    assert_eq!(check(&two, &[remove("ufw allow 22/tcp")], &ssh(22)), safe());
}

#[test]
fn ssh_from_one_network_only_is_restricted() {
    let model = ufw(false, "ufw allow from 10.0.0.0/8 to any port 22 proto tcp\n");

    assert_eq!(
        check(&model, &[Change::Enable], &ssh(22)),
        Verdict::Restricted {
            ports: vec![22],
            warnings: Vec::new()
        }
    );
    let narrowed = ufw(true, "ufw allow 22/tcp\n");
    let ban = add(spec(RuleAction::Deny, PortSpec::Single(22), "203.0.113.7"));
    assert!(matches!(check(&narrowed, &[ban], &ssh(22)), Verdict::Restricted { .. }));
}

#[test]
fn an_existing_ban_does_not_block_unrelated_changes() {
    let model = ufw(true, "ufw deny from 203.0.113.7\nufw allow 22/tcp\n");

    let web = add(spec(RuleAction::Allow, PortSpec::Single(443), ""));
    assert_eq!(check(&model, &[web], &ssh(22)), safe());
}

#[test]
fn a_rule_the_panel_cannot_read_blocks_anything_that_could_close_ssh() {
    let model = ufw(true, "ufw deny in on eth0\nufw allow 22/tcp\n");

    let deny = add(spec(RuleAction::Deny, PortSpec::Single(5432), ""));
    assert!(matches!(
        check(&model, &[deny], &ssh(22)),
        Verdict::Refused(Refusal::UnknownRule(_))
    ));
    let allow = add(spec(RuleAction::Allow, PortSpec::Single(443), ""));
    assert_eq!(check(&model, &[allow], &ssh(22)), safe());
    assert_eq!(check(&model, &[Change::Disable], &ssh(22)), safe());
}

#[test]
fn losing_a_proxy_port_only_warns() {
    let model = ufw(false, "ufw allow 22/tcp\n");
    let required = [need(22, PortPurpose::Ssh), need(443, PortPurpose::Proxy)];

    let Verdict::Safe { warnings } = check(&model, &[Change::Enable], &required) else {
        panic!("the proxy port must not refuse the change");
    };
    assert_eq!(warnings, ["443/tcp for the proxy is not allowed in."]);
}

#[test]
fn the_panel_and_tunnel_ports_are_essential_on_the_panel_host() {
    let model = ufw(false, "ufw allow 22/tcp\n");
    let required = [
        need(22, PortPurpose::Ssh),
        need(8000, PortPurpose::Panel),
        need(7000, PortPurpose::AgentLink),
    ];

    assert_eq!(check(&model, &[Change::Enable], &required), locks_out(&[7000, 8000]));
}

const PUBLIC: &str =
    "public (active)\n  target: default\n  interfaces: eth0\n  sources: \n  services: ssh\n  ports: \n  rich rules: \n";

#[test]
fn the_firewalld_ssh_service_opens_port_22_only() {
    let model = firewalld(&[("public", PUBLIC, true)]);
    let drop_ssh = [Change::Remove {
        zone: "public".into(),
        entry: parse_zone("public", PUBLIC, true)
            .removable
            .first()
            .and_then(|(.., removal)| removal.model_entry().1),
    }];

    assert_eq!(check(&model, &drop_ssh, &ssh(22)), locks_out(&[22]));
    let mut off = model;
    off.active = false;
    assert_eq!(check(&off, &[Change::Enable], &ssh(2222)), locks_out(&[2222]));
}

#[test]
fn every_active_zone_has_to_let_ssh_in() {
    let internal = "internal (active)\n  target: default\n  interfaces: eth1\n  services: \n  ports: \n";
    let model = firewalld(&[("public", PUBLIC, true), ("internal", internal, false)]);
    let off = FirewallModel { active: false, ..model };

    assert_eq!(check(&off, &[Change::Enable], &ssh(22)), locks_out(&[22]));
}

#[test]
fn a_rich_drop_wins_over_the_service_and_a_low_priority_reject_does_not() {
    let dropped = "public (active)\n  target: default\n  interfaces: eth0\n  services: ssh\n  rich rules: \n\trule port port=\"22\" protocol=\"tcp\" drop\n";
    let libvirt = "libvirt (active)\n  target: ACCEPT\n  interfaces: virbr0\n  services: ssh\n  rich rules: \n\trule priority=\"32767\" reject\n";
    let off = |listing: &str| FirewallModel {
        active: false,
        ..firewalld(&[("public", listing, true)])
    };

    assert_eq!(check(&off(dropped), &[Change::Enable], &ssh(22)), locks_out(&[22]));
    assert_eq!(check(&off(libvirt), &[Change::Enable], &ssh(22)), safe());
}

#[test]
fn a_source_only_zone_restricts_rather_than_locks_out() {
    let banned = "drop (active)\n  target: DROP\n  interfaces: \n  sources: 203.0.113.0/24\n";
    let model = firewalld(&[("public", PUBLIC, true), ("drop", banned, false)]);
    let off = FirewallModel { active: false, ..model };

    assert!(matches!(
        check(&off, &[Change::Enable], &ssh(22)),
        Verdict::Restricted { .. }
    ));
}

#[test]
fn firewalld_listings_name_their_removable_lines() {
    let listing = "public (active)\n  target: default\n  services: dhcpv6-client ssh\n  ports: 8080/tcp 6000-6007/udp\n  rich rules: \n\trule family=\"ipv4\" source address=\"10.0.0.0/8\" port port=\"5432\" protocol=\"tcp\" accept\n";
    let parsed = parse_zone("public", listing, true);

    let values: Vec<&str> = parsed.removable.iter().map(|(_, value, _)| value.as_str()).collect();
    assert_eq!(values[..4], ["dhcpv6-client", "ssh", "8080/tcp", "6000-6007/udp"]);
    let fingerprints: std::collections::HashSet<String> = parsed
        .removable
        .iter()
        .map(|(.., removal)| removal.fingerprint())
        .collect();
    assert_eq!(fingerprints.len(), 5);
    assert_eq!(
        parse_active_zones("libvirt\n  interfaces: virbr0\npublic (default)\n  interfaces: eth0\n"),
        ["libvirt", "public"]
    );
}

#[test]
fn ufw_listings_keep_order_and_say_what_can_be_deleted() {
    let added = "Added user rules (see 'ufw status' for running firewall):\n\
                 ufw allow 22/tcp\n\
                 ufw allow from 10.0.0.0/8 to any port 5432 proto tcp\n\
                 ufw allow 80,443/tcp\n\
                 ufw allow OpenSSH\n\
                 ufw deny out 25\n\
                 ufw route allow in on eth0 out on eth1\n\
                 ufw allow 6000:6007/udp comment 'game servers'\n";
    let rules = parse_ufw_added(added);

    let targets: Vec<&str> = rules.iter().map(|rule| rule.to.as_str()).collect();
    assert_eq!(
        targets,
        ["22/tcp", "5432/tcp", "80,443/tcp", "OpenSSH", "6000:6007/udp"]
    );
    assert_eq!(
        rules.iter().map(|rule| rule.spec.is_some()).collect::<Vec<_>>(),
        [true, true, false, false, true]
    );
    assert_eq!(rules[1].from, "10.0.0.0/8");
    assert_eq!(rules[4].comment.as_deref(), Some("game servers"));
    assert!(parse_ufw_added("Added user rules (see 'ufw status' for running firewall):\n(None)\n").is_empty());

    let status = "Status: active\nLogging: on (low)\nDefault: deny (incoming), allow (outgoing), disabled (routed)\n";
    assert_eq!(parse_ufw_default(status), Some(IncomingPolicy::Deny));
    assert_eq!(parse_ufw_default("Status: inactive\n"), None);
}

fn protected() -> Vec<RequiredPort> {
    let udp = |port, purpose| RequiredPort {
        port,
        protocol: NetworkProtocol::Udp,
        purpose,
        source: RuleSource::Any,
    };
    vec![
        need(22, PortPurpose::Ssh),
        udp(7443, PortPurpose::AgentLink),
        need(2377, PortPurpose::Swarm),
        need(7946, PortPurpose::Swarm),
        udp(7946, PortPurpose::Swarm),
        udp(4789, PortPurpose::Swarm),
    ]
}

#[test]
fn a_protected_port_cannot_be_denied_from_anywhere_or_one_address() {
    let model = ufw(true, "ufw allow 22/tcp\n");
    for port in ["22/tcp", "7443/udp", "2377/tcp", "7946/tcp", "7946/udp", "4789/udp"] {
        for rule in [format!("ufw deny {port}"), format!("ufw reject {port}")] {
            let parsed = parse_ufw_added(&rule).pop().unwrap().spec.unwrap();
            assert!(touches_protected(&model, &[add(parsed)], &protected()), "{rule}");
        }
    }
    let banned = add(spec(RuleAction::Deny, PortSpec::Single(22), "203.0.113.7"));
    assert!(touches_protected(&model, &[banned], &protected()));
    let database = add(spec(RuleAction::Deny, PortSpec::Single(5432), ""));
    assert!(!touches_protected(&model, &[database], &protected()));
}

#[test]
fn the_rules_holding_protected_ports_cannot_be_removed() {
    let added = "ufw allow 22/tcp\nufw allow 22\nufw allow 7443/udp\nufw allow 4789/udp\nufw allow 80/tcp\nufw allow 7000:7500/udp\n";
    let model = ufw(true, added);

    for rule in [
        "ufw allow 22/tcp",
        "ufw allow 22",
        "ufw allow 7443/udp",
        "ufw allow 4789/udp",
    ] {
        assert!(touches_protected(&model, &[remove(rule)], &protected()), "{rule}");
    }
    // A wider rule over a port that has its own allow is free to go, as is an unrelated one.
    for rule in ["ufw allow 80/tcp", "ufw allow 7000:7500/udp"] {
        assert!(!touches_protected(&model, &[remove(rule)], &protected()), "{rule}");
    }
}

#[test]
fn the_only_rule_for_a_protected_port_is_held_even_when_narrowed() {
    let model = ufw(true, "ufw allow from 10.0.0.0/8 to any port 2377 proto tcp\n");
    let entry = &model.zones[0].entries[0];

    assert!(holds_open(&model, "", entry, &protected()));
}

#[test]
fn swarm_ports_narrowed_to_the_cluster_are_accepted() {
    let model = ufw(false, "ufw allow from 10.0.0.0/8 to any port 2377 proto tcp\n");
    let required = [need(2377, PortPurpose::Swarm)];

    assert_eq!(check(&model, &[Change::Enable], &required), safe());
}

fn peer_need(port: u16, address: &str) -> RequiredPort {
    RequiredPort {
        source: RuleSource::parse(address).unwrap(),
        ..need(port, PortPurpose::Swarm)
    }
}

#[test]
fn a_swarm_port_has_to_be_open_to_every_peer() {
    let one = ufw(false, "ufw allow from 203.0.113.7 to any port 2377 proto tcp\n");
    let peers = [peer_need(2377, "203.0.113.7"), peer_need(2377, "203.0.113.8")];

    assert_eq!(check(&one, &[Change::Enable], &peers[..1]), safe());
    assert_eq!(check(&one, &[Change::Enable], &peers), locks_out(&[2377]));
}

#[test]
fn an_open_to_anywhere_swarm_rule_can_go_once_the_peers_have_their_own() {
    let added = "ufw allow from 203.0.113.7 to any port 2377 proto tcp\nufw allow 2377/tcp\n";
    let model = ufw(true, added);
    let peers = [peer_need(2377, "203.0.113.7")];
    let scoped = "ufw allow from 203.0.113.7 to any port 2377 proto tcp";

    assert!(!touches_protected(&model, &[remove("ufw allow 2377/tcp")], &peers));
    assert!(touches_protected(&model, &[remove(scoped)], &peers));
    let stranger = add(spec(RuleAction::Deny, PortSpec::Single(2377), "198.51.100.1"));
    assert!(!touches_protected(&model, &[stranger], &peers));
    let peer = add(spec(RuleAction::Deny, PortSpec::Single(2377), "203.0.113.7"));
    assert!(touches_protected(&model, &[peer], &peers));
}
