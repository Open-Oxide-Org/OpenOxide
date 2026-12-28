//! The pure planner: subnets, addresses, who keeps a connection open and what a config says.

use app::services::wireguard::plan::{
    self, DEFAULT_CIDR, Member, PlanError, allocate_address, conflict, device_config, free_cidr, is_behind, parse_cidr,
    server_config,
};
use os::network::{parse_addresses, parse_route_table};
use os::wireguard::WireGuardKeypair;

fn member(address: &str, endpoint: Option<&str>) -> Member {
    Member {
        public_key: WireGuardKeypair::generate().unwrap().public_key,
        address: address.parse().unwrap(),
        endpoint_host: endpoint.map(str::to_string),
        listen_port: 51820,
    }
}

#[test]
fn accepts_private_subnets_and_clears_host_bits() {
    assert_eq!(parse_cidr(DEFAULT_CIDR).unwrap().to_string(), "10.210.0.0/24");
    assert_eq!(parse_cidr("10.5.6.7/24").unwrap().to_string(), "10.5.6.0/24");
    assert!(parse_cidr("172.16.0.0/16").is_ok());
    assert!(parse_cidr("192.168.8.0/28").is_ok());
}

#[test]
fn refuses_shared_public_and_oddly_sized_subnets() {
    for shared in ["100.64.0.0/10", "100.100.0.0/24", "100.127.255.0/24", "100.0.0.0/8"] {
        assert_eq!(parse_cidr(shared), Err(PlanError::SharedRange), "{shared}");
    }
    assert_eq!(parse_cidr("8.8.8.0/24"), Err(PlanError::NotPrivate));
    assert_eq!(parse_cidr("172.32.0.0/24"), Err(PlanError::NotPrivate));
    assert_eq!(parse_cidr("10.0.0.0/8"), Err(PlanError::PrefixOutOfRange));
    assert_eq!(parse_cidr("10.0.0.0/30"), Err(PlanError::PrefixOutOfRange));
    assert_eq!(parse_cidr("fd00::/64"), Err(PlanError::InvalidCidr));
}

#[test]
fn finds_overlapping_routes_but_not_its_own() {
    let cidr = parse_cidr(DEFAULT_CIDR).unwrap();
    let mut used = parse_route_table("default via 10.210.0.1 dev eth0\n10.210.0.0/24 dev oxwg0 scope link\n");
    used.extend(parse_addresses("2: eth0    inet 192.168.1.5/24 scope global eth0"));
    assert!(conflict(cidr, &used).is_none());

    let wider = parse_route_table("10.0.0.0/8 via 10.1.1.1 dev eth0\n");
    assert_eq!(conflict(cidr, &wider).unwrap().interface.as_deref(), Some("eth0"));
    let narrower = parse_addresses("3: docker0    inet 10.210.0.129/25 scope global docker0");
    assert!(conflict(cidr, &narrower).is_some());

    let taken = ["10.210.0.0/16".parse().unwrap(), "10.211.0.0/24".parse().unwrap()];
    assert_eq!(free_cidr(&taken).unwrap().to_string(), "10.212.0.0/24");
}

#[test]
fn allocates_the_lowest_free_address_until_the_subnet_is_full() {
    let cidr = parse_cidr("10.1.0.0/28").unwrap();
    let mut taken = vec!["10.1.0.1".parse().unwrap(), "10.1.0.3".parse().unwrap()];
    assert_eq!(allocate_address(cidr, &taken).unwrap().to_string(), "10.1.0.2");
    taken = cidr.hosts().collect();
    assert_eq!(taken.len(), 14);
    assert_eq!(allocate_address(cidr, &taken), Err(PlanError::Exhausted));
}

#[test]
fn only_the_side_that_cannot_be_dialled_keeps_the_connection_open() {
    let cidr = parse_cidr(DEFAULT_CIDR).unwrap();
    let public = member("10.210.0.1", Some("203.0.113.9"));
    let behind_nat = member("10.210.0.2", None);
    let everyone = [public.clone(), behind_nat.clone()];
    let render = |own: &Member| {
        let keys = WireGuardKeypair::generate().unwrap();
        server_config(keys.private_key, cidr, 1420, own, &everyone)
            .unwrap()
            .render()
    };

    let from_nat = render(&behind_nat);
    assert!(from_nat.contains("Address = 10.210.0.2/24"));
    assert!(from_nat.contains("Endpoint = 203.0.113.9:51820"));
    assert!(from_nat.contains("PersistentKeepalive = 25"));
    let from_public = render(&public);
    assert!(from_public.contains("AllowedIPs = 10.210.0.2/32"));
    assert!(!from_public.contains("Endpoint ="));
    assert!(!from_public.contains("PersistentKeepalive"));
    assert_eq!(from_public.matches("[Peer]").count(), 1, "never its own peer");

    assert!(plan::direct_path(&public, &behind_nat));
    assert!(!plan::direct_path(&behind_nat, &member("10.210.0.3", None)));
}

#[test]
fn a_device_dials_the_reachable_servers_and_routes_nothing_else() {
    let device = member("10.210.0.5", None);
    let servers = [member("10.210.0.1", Some("203.0.113.9")), member("10.210.0.2", None)];
    let keys = WireGuardKeypair::generate().unwrap();
    let held = device_config(Some(keys.private_key.clone()), 1420, &device, &servers).unwrap();

    assert!(held.contains(&format!("PrivateKey = {}", keys.private_key.expose())));
    assert!(held.contains("Address = 10.210.0.5/32"));
    assert_eq!(held.matches("[Peer]").count(), 1);
    assert!(held.contains("AllowedIPs = 10.210.0.1/32"));
    assert!(held.contains("PersistentKeepalive = 25"));
    assert!(!held.contains("DNS"));
    assert!(!held.contains("0.0.0.0/0"));

    let own = device_config(None, 1420, &device, &servers).unwrap();
    assert!(own.contains("PrivateKey = <your private key>"));
}

#[test]
fn a_server_is_behind_until_it_applies_the_latest_revision() {
    assert!(is_behind(0, 1));
    assert!(is_behind(3, 4));
    assert!(!is_behind(4, 4));
}
