use super::parse_ports;
use crate::OsCli;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, LocalExecutor};

#[test]
fn the_effective_configuration_is_asked_for() {
    let executor = CommandExecutor::Local(LocalExecutor::new());

    assert_eq!(OsCli::new(&executor).system().sshd_config().build_str(), "sshd '-T'");
}

#[test]
fn every_port_line_counts() {
    assert_eq!(
        parse_ports("port 2222\nport 22\naddressfamily any\ngatewayports no\n"),
        [22, 2222]
    );
}

#[test]
fn listen_addresses_override_the_port_directive() {
    let config = "port 22\nlistenaddress 0.0.0.0:2200\nlistenaddress [::]:2200\n";

    assert_eq!(parse_ports(config), [2200]);
}

#[test]
fn output_without_a_port_reveals_none() {
    assert!(parse_ports("sshd: no hostkeys available\n").is_empty());
}
