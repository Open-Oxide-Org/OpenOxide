//! What the mesh should look like. Pure: nothing here touches a host or the database.

use std::net::Ipv4Addr;

use ipnet::{IpNet, Ipv4Net};
use os::network::NetworkRoute;
use os::wireguard::{
    WireGuardConfig, WireGuardConfigBuilder, WireGuardConfigError, WireGuardPeerBuilder, WireGuardPrivateKey,
    WireGuardRoutingTable,
};

/// Deliberately not `wg*`, so Docker address detection never picks the mesh on its own.
pub const INTERFACE: &str = "oxwg0";
pub const DEFAULT_CIDR: &str = "10.210.0.0/24";
pub const DEFAULT_PORT: u16 = 51820;
pub const DEFAULT_MTU: u16 = 1420;
pub const KEEPALIVE_SECONDS: u16 = 25;
/// Stands where the key goes in a config for a device whose key the panel never held.
pub const OWN_KEY_PLACEHOLDER: &str = "<your private key>";

const PRIVATE_RANGES: [&str; 3] = ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16"];
/// Carrier-grade NAT, which Tailscale and other overlays use.
const SHARED_RANGE: &str = "100.64.0.0/10";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PlanError {
    #[error("Enter an IPv4 subnet such as 10.210.0.0/24.")]
    InvalidCidr,
    #[error("The subnet must be between /16 and /28.")]
    PrefixOutOfRange,
    #[error("The subnet must be inside 10.0.0.0/8, 172.16.0.0/12 or 192.168.0.0/16.")]
    NotPrivate,
    #[error("100.64.0.0/10 is used by Tailscale and carrier NAT. Choose a private subnet.")]
    SharedRange,
    #[error("The subnet has no free address left.")]
    Exhausted,
}

fn range(text: &str) -> Ipv4Net {
    text.parse().expect("a constant subnet")
}

fn overlaps(left: Ipv4Net, right: Ipv4Net) -> bool {
    left.contains(&right.network()) || right.contains(&left.network())
}

/// The mesh subnet, host bits cleared.
pub fn parse_cidr(text: &str) -> Result<Ipv4Net, PlanError> {
    let network = text
        .trim()
        .parse::<Ipv4Net>()
        .map_err(|_| PlanError::InvalidCidr)?
        .trunc();
    if overlaps(network, range(SHARED_RANGE)) {
        return Err(PlanError::SharedRange);
    }
    if !(16..=28).contains(&network.prefix_len()) {
        return Err(PlanError::PrefixOutOfRange);
    }
    if !PRIVATE_RANGES.iter().any(|private| range(private).contains(&network)) {
        return Err(PlanError::NotPrivate);
    }
    Ok(network)
}

/// The first route or address of a host, other than the mesh's own, that shares addresses with it.
pub fn conflict(cidr: Ipv4Net, routes: &[NetworkRoute]) -> Option<&NetworkRoute> {
    routes
        .iter()
        .filter(|route| route.interface.as_deref() != Some(INTERFACE))
        .find(|route| match route.destination {
            IpNet::V4(used) => used.prefix_len() > 0 && overlaps(cidr, used),
            IpNet::V6(_) => false,
        })
}

/// The first `10.x.0.0/24` from the default upwards that none of `used` overlaps.
pub fn free_cidr(used: &[IpNet]) -> Option<Ipv4Net> {
    (210..=255u8).chain(0..210).find_map(|second| {
        let candidate = Ipv4Net::new(Ipv4Addr::new(10, second, 0, 0), 24).ok()?;
        let taken = used.iter().any(|network| match network {
            IpNet::V4(used) => used.prefix_len() > 0 && overlaps(candidate, *used),
            IpNet::V6(_) => false,
        });
        (!taken).then_some(candidate)
    })
}

/// The lowest host address nothing holds.
pub fn allocate_address(cidr: Ipv4Net, taken: &[Ipv4Addr]) -> Result<Ipv4Addr, PlanError> {
    cidr.hosts()
        .find(|address| !taken.contains(address))
        .ok_or(PlanError::Exhausted)
}

/// One member of the mesh as a configuration sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub public_key: String,
    pub address: Ipv4Addr,
    /// `None` when others cannot dial it, such as a device or a server behind NAT.
    pub endpoint_host: Option<String>,
    pub listen_port: u16,
}

impl Member {
    fn endpoint(&self) -> Option<String> {
        self.endpoint_host
            .as_ref()
            .map(|host| format!("{host}:{}", self.listen_port))
    }
}

/// Without a relay, one of the two has to be dialable.
pub fn direct_path(left: &Member, right: &Member) -> bool {
    left.endpoint_host.is_some() || right.endpoint_host.is_some()
}

/// The side others cannot dial keeps its NAT mapping open towards the side it dials.
fn keepalive(own: &Member, other: &Member) -> bool {
    own.endpoint_host.is_none() && other.endpoint_host.is_some()
}

fn peer(own: &Member, other: &Member) -> Result<os::wireguard::WireGuardPeer, WireGuardConfigError> {
    let mut peer = WireGuardPeerBuilder::new(&other.public_key).allowed_ip(format!("{}/32", other.address));
    if let Some(endpoint) = other.endpoint() {
        peer = peer.endpoint(endpoint);
    }
    if keepalive(own, other) {
        peer = peer.persistent_keepalive(KEEPALIVE_SECONDS);
    }
    peer.build()
}

/// A server's configuration: a peer for every other member. No default route and no routing table
/// entries beyond the mesh subnet, so the host's own traffic is untouched.
pub fn server_config(
    private_key: WireGuardPrivateKey,
    cidr: Ipv4Net,
    mtu: u16,
    own: &Member,
    others: &[Member],
) -> Result<WireGuardConfig, WireGuardConfigError> {
    let mut config = WireGuardConfigBuilder::new(private_key)
        .address(format!("{}/{}", own.address, cidr.prefix_len()))
        .listen_port(own.listen_port)
        .mtu(mtu)
        .table(WireGuardRoutingTable::Off);
    for other in others.iter().filter(|other| other.public_key != own.public_key) {
        config = config.peer(peer(own, other)?);
    }
    config.build()
}

/// The text a device imports: the servers it can dial, and nothing that routes its other traffic.
/// Without `private_key` the placeholder stands in for it.
pub fn device_config(
    private_key: Option<WireGuardPrivateKey>,
    mtu: u16,
    own: &Member,
    servers: &[Member],
) -> Result<String, WireGuardConfigError> {
    let held = private_key.is_some();
    // Validation wants a well formed key; the device's own public key has the right shape.
    let key = private_key.unwrap_or_else(|| own.public_key.as_str().into());
    let mut config = WireGuardConfigBuilder::new(key)
        .address(format!("{}/32", own.address))
        .mtu(mtu);
    for server in servers.iter().filter(|server| server.endpoint_host.is_some()) {
        config = config.peer(peer(own, server)?);
    }
    let rendered = config.build()?.render();
    Ok(if held {
        rendered
    } else {
        rendered.replacen(
            &format!("PrivateKey = {}", own.public_key),
            &format!("PrivateKey = {OWN_KEY_PLACEHOLDER}"),
            1,
        )
    })
}

/// Whether a server still has to be brought up to the network's revision.
pub fn is_behind(applied_revision: i32, network_revision: i32) -> bool {
    applied_revision < network_revision
}
