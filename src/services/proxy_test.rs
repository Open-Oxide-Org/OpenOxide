use super::*;

fn socket(protocol: SocketProtocol, port: u16) -> ListeningSocket {
    ListeningSocket {
        protocol,
        address: "0.0.0.0".into(),
        port,
        process: None,
        pid: None,
        user: None,
    }
}

#[test]
fn only_a_tcp_listener_on_a_web_port_blocks_the_proxy() {
    let free = [socket(SocketProtocol::Tcp, 8080), socket(SocketProtocol::Udp, 443)];
    assert_eq!(web_port_taken(&free), None);
    assert_eq!(web_port_taken(&[socket(SocketProtocol::Tcp, 443)]), Some(443));
    assert_eq!(web_port_taken(&[socket(SocketProtocol::Tcp, 80)]), Some(80));
}

#[test]
fn a_log_view_keeps_the_last_lines_whole() {
    assert_eq!(last_lines("a\nb\nc\n", 2), "b\nc\n");
    assert_eq!(last_lines("a", 5), "a");
}
