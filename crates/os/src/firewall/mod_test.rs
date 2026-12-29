use super::{
    FirewallBackend, FirewallRuleSpec, NetworkProtocol, PortSpec, RichRule, RuleAction, RuleComment, RuleSource,
};
use crate::OsCli;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, LocalExecutor};

#[test]
fn firewall_actions_build_typed_commands() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let os = OsCli::new(&executor);
    assert_eq!(
        os.firewall().rules().numbered().verbose().build_str(),
        "ufw status numbered verbose"
    );
    assert_eq!(
        os.firewall().inspect(FirewallBackend::Firewalld).build_str(),
        "firewall-cmd --list-all"
    );
}

fn spec(action: RuleAction, port: PortSpec, protocol: Option<NetworkProtocol>, source: &str) -> FirewallRuleSpec {
    FirewallRuleSpec {
        action,
        port: Some(port),
        protocol,
        source: if source.is_empty() {
            RuleSource::Any
        } else {
            RuleSource::parse(source).unwrap()
        },
    }
}

#[test]
fn ufw_allow_with_a_source_and_protocol_names_the_protocol_first() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let os = OsCli::new(&executor);

    assert_eq!(
        os.firewall()
            .allow_port("22")
            .protocol(NetworkProtocol::Tcp)
            .from_ip("10.0.0.0/8")
            .build_str(),
        "ufw 'allow' 'proto' 'tcp' 'from' '10.0.0.0/8' 'to' 'any' 'port' '22'"
    );
}

#[test]
fn ufw_changes_are_written_by_rule_not_number() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let ufw = OsCli::new(&executor).firewall().ufw();
    let tcp = Some(NetworkProtocol::Tcp);

    assert_eq!(
        ufw.add(spec(RuleAction::Allow, PortSpec::Single(22), tcp, "10.0.0.0/8"))
            .prepend()
            .build_str(),
        "ufw 'prepend' 'allow' 'proto' 'tcp' 'from' '10.0.0.0/8' 'to' 'any' 'port' '22'"
    );
    assert_eq!(
        ufw.add(spec(RuleAction::Deny, PortSpec::Range(6000, 6007), tcp, ""))
            .build_str(),
        "ufw 'deny' '6000:6007/tcp'"
    );
    assert_eq!(
        ufw.delete(spec(RuleAction::Limit, PortSpec::Single(22), None, ""))
            .build_str(),
        "ufw '--force' 'delete' 'limit' '22'"
    );
    assert_eq!(ufw.show_added().build_str(), "ufw 'show' 'added'");
}

#[test]
fn firewalld_reads_and_writes_name_their_zone() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let firewalld = OsCli::new(&executor).firewall().firewalld();
    let tcp = NetworkProtocol::Tcp;
    let range = PortSpec::Range(6000, 6007);

    assert_eq!(firewalld.state().build_str(), "firewall-cmd '--state'");
    assert_eq!(
        firewalld.default_zone().build_str(),
        "firewall-cmd '--get-default-zone'"
    );
    assert_eq!(
        firewalld.active_zones().build_str(),
        "firewall-cmd '--get-active-zones'"
    );
    assert_eq!(
        firewalld.list("public").permanent(false).build_str(),
        "firewall-cmd '--zone=public' '--list-all'"
    );
    assert_eq!(
        firewalld.add_port("public", range, tcp).permanent(true).build_str(),
        "firewall-cmd '--permanent' '--zone=public' '--add-port=6000-6007/tcp'"
    );
    assert_eq!(
        firewalld.remove_port("public", range, tcp).permanent(false).build_str(),
        "firewall-cmd '--zone=public' '--remove-port=6000-6007/tcp'"
    );
    assert_eq!(
        firewalld.remove_service("public", "ssh").permanent(false).build_str(),
        "firewall-cmd '--zone=public' '--remove-service=ssh'"
    );
    assert_eq!(
        firewalld
            .offline_add_port("public", PortSpec::Single(22), tcp)
            .build_str(),
        "firewall-offline-cmd '--zone=public' '--add-port=22/tcp'"
    );
    assert_eq!(
        firewalld.offline_list("public").build_str(),
        "firewall-offline-cmd '--zone=public' '--list-all'"
    );
    assert_eq!(
        firewalld.offline_default_zone().build_str(),
        "firewall-offline-cmd '--get-default-zone'"
    );
}

#[test]
fn rich_rules_carry_the_source_family() {
    let tcp = Some(NetworkProtocol::Tcp);
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let firewalld = OsCli::new(&executor).firewall().firewalld();
    let v6 = RichRule::from_spec(&spec(RuleAction::Deny, PortSpec::Single(22), tcp, "2001:db8::/32")).unwrap();

    assert_eq!(
        v6.as_str(),
        r#"rule family="ipv6" source address="2001:db8::/32" port port="22" protocol="tcp" drop"#
    );
    assert_eq!(
        RichRule::from_spec(&spec(RuleAction::Deny, PortSpec::Single(80), tcp, ""))
            .unwrap()
            .as_str(),
        r#"rule port port="80" protocol="tcp" drop"#
    );
    assert_eq!(
        firewalld.add_rich("public", &v6).permanent(false).build_str(),
        format!("firewall-cmd '--zone=public' '--add-rich-rule={}'", v6.as_str())
    );
    assert_eq!(
        firewalld.remove_rich("public", &v6).permanent(true).build_str(),
        format!(
            "firewall-cmd '--permanent' '--zone=public' '--remove-rich-rule={}'",
            v6.as_str()
        )
    );
}

#[test]
fn ports_and_sources_are_validated() {
    assert_eq!(PortSpec::single(0), None);
    assert_eq!(PortSpec::range(20, 20), None);
    assert_eq!(PortSpec::range(30, 20), None);
    assert_eq!(RuleSource::parse("not-an-address"), None);
    assert_eq!(
        RuleSource::parse("192.0.2.7").unwrap().text().as_deref(),
        Some("192.0.2.7")
    );
    assert_eq!(
        RuleSource::parse("10.1.2.3/8").unwrap().text().as_deref(),
        Some("10.0.0.0/8")
    );
    let range_without_protocol = spec(RuleAction::Allow, PortSpec::Range(1, 2), None, "");
    assert!(!range_without_protocol.is_valid());
}

#[test]
fn a_ufw_comment_comes_after_the_rule() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let ufw = OsCli::new(&executor).firewall().ufw();
    let rule = spec(
        RuleAction::Allow,
        PortSpec::Single(7443),
        Some(NetworkProtocol::Udp),
        "",
    );

    assert_eq!(
        ufw.add(rule).prepend().comment(RuleComment::AgentLink).build_str(),
        "ufw 'prepend' 'allow' '7443/udp' 'comment' 'OpenOxide agent (iroh UDP)'"
    );
}
