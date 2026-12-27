//! The manual-ban lockout guard and the parsers that feed it, with no host involved.

use std::net::IpAddr;

use app::services::fail2ban::guard::{
    Protected, Refusal, Warning, check, covers, parse_interface_addresses, parse_ip, parse_peers,
};

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn protected() -> Protected {
    Protected {
        panel: vec![ip("192.0.2.10"), ip("2001:db8::10")],
        server: vec![ip("192.0.2.20")],
        admin: Some(ip("192.0.2.30")),
        known_servers: vec![ip("192.0.2.40")],
        ssh_clients: vec![ip("192.0.2.50")],
    }
}

#[test]
fn loopback_unspecified_multicast_and_link_local_are_never_banned() {
    for address in [
        "127.0.0.1",
        "127.9.9.9",
        "::1",
        "0.0.0.0",
        "::",
        "224.0.0.1",
        "ff02::1",
        "169.254.169.254",
        "fe80::1",
        "255.255.255.255",
        "::ffff:127.0.0.1",
    ] {
        assert_eq!(check(ip(address), &protected()), Err(Refusal::NotRoutable), "{address}");
    }
}

#[test]
fn the_panel_the_server_and_the_admin_are_refused_in_every_spelling() {
    for (address, refusal) in [
        ("192.0.2.10", Refusal::Panel),
        ("::ffff:192.0.2.10", Refusal::Panel),
        ("2001:0db8:0:0::10", Refusal::Panel),
        ("192.0.2.20", Refusal::Server),
        ("192.0.2.30", Refusal::You),
    ] {
        assert_eq!(check(ip(address), &protected()), Err(refusal), "{address}");
    }
}

#[test]
fn other_servers_and_open_ssh_sessions_need_confirming_and_strangers_do_not() {
    assert_eq!(check(ip("192.0.2.40"), &protected()), Ok(Some(Warning::KnownServer)));
    assert_eq!(check(ip("192.0.2.50"), &protected()), Ok(Some(Warning::ConnectedSsh)));
    assert_eq!(check(ip("198.51.100.7"), &protected()), Ok(None));
}

#[test]
fn only_a_single_address_parses() {
    assert_eq!(parse_ip("::ffff:192.0.2.1"), Some(ip("192.0.2.1")));
    for bad in [
        "notanip",
        "192.0.2.0/24",
        "192.0.2.1 192.0.2.2",
        "fe80::1%eth0",
        "",
        "192.0.2.1;id",
    ] {
        assert_eq!(parse_ip(bad), None, "{bad}");
    }
}

#[test]
fn an_ignore_list_covers_an_address_by_itself_or_in_a_block() {
    let entries = ["127.0.0.0/8", "example.com", "192.0.2.10", "2001:db8::/32"].map(String::from);
    assert!(covers(&entries, ip("192.0.2.10")));
    assert!(covers(&entries, ip("2001:db8::10")));
    assert!(!covers(&entries, ip("192.0.2.11")));
}

#[test]
fn host_addresses_are_read_from_ip_and_ss() {
    let interfaces = "1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever\n\
                      2: eth0    inet 192.0.2.20/24 brd 192.0.2.255 scope global eth0\n\
                      2: eth0    inet6 2001:db8::20/64 scope global \n";
    assert_eq!(
        parse_interface_addresses(interfaces),
        [ip("127.0.0.1"), ip("192.0.2.20"), ip("2001:db8::20")]
    );

    let sockets = "0      0      192.0.2.20:22      192.0.2.50:51000\n\
                   0      0      [2001:db8::20]:22  [2001:db8::50]:51001\n\
                   0      0      [::ffff:192.0.2.20]:22 [::ffff:192.0.2.60]:51002\n";
    assert_eq!(
        parse_peers(sockets),
        [ip("192.0.2.50"), ip("2001:db8::50"), ip("192.0.2.60")]
    );
}
