//! Keeps requests to URLs that users type away from the panel itself and from cloud metadata.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use laravel::http::client::{PendingRequest, reqwest};
use url::{Host, Url};

use crate::config::outbound::Outbound;

/// What an address leads to, as far as an outbound request cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Public,
    Private,
    /// The panel itself, its link, or a metadata service: never a legitimate target.
    Forbidden,
}

/// Azure's host agent and Alibaba's metadata service, which sit outside link-local.
const METADATA_V4: [Ipv4Addr; 2] = [Ipv4Addr::new(168, 63, 129, 16), Ipv4Addr::new(100, 100, 100, 200)];
const METADATA_V6: Ipv6Addr = Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254);

pub fn reach(address: IpAddr) -> Reach {
    match address {
        IpAddr::V4(address) => reach_v4(address),
        IpAddr::V6(address) => reach_v6(address),
    }
}

fn reach_v4(address: Ipv4Addr) -> Reach {
    let [first, second, ..] = address.octets();
    if first == 0
        || address.is_loopback()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || METADATA_V4.contains(&address)
    {
        return Reach::Forbidden;
    }
    let shared = first == 100 && (64..128).contains(&second);
    let benchmarking = first == 198 && (second == 18 || second == 19);
    match address.is_private() || shared || benchmarking {
        true => Reach::Private,
        false => Reach::Public,
    }
}

fn reach_v6(address: Ipv6Addr) -> Reach {
    let segments = address.segments();
    if address.is_loopback()
        || address.is_unspecified()
        || address.is_multicast()
        || address.is_unicast_link_local()
        || address == METADATA_V6
    {
        return Reach::Forbidden;
    }
    // IPv4 carried inside IPv6: mapped, or through the well-known NAT64 prefix.
    if let Some(inner) = address.to_ipv4_mapped() {
        return reach_v4(inner);
    }
    if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let [a, b] = segments[6].to_be_bytes();
        let [c, d] = segments[7].to_be_bytes();
        return reach_v4(Ipv4Addr::new(a, b, c, d));
    }
    match address.is_unique_local() {
        true => Reach::Private,
        false => Reach::Public,
    }
}

/// A checked destination. [`apply`](Self::apply) pins a request to the addresses that were checked.
#[derive(Debug)]
pub struct Destination {
    pin: Option<(String, Vec<SocketAddr>)>,
}

impl Destination {
    /// Follows no redirect, which would lead somewhere unchecked, and resolves no name again.
    pub fn apply(self, request: PendingRequest) -> PendingRequest {
        request.configure_transport(move |transport| {
            let transport = transport.redirect(reqwest::redirect::Policy::none());
            match &self.pin {
                Some((name, addresses)) => transport.resolve_to_addrs(name, addresses),
                None => transport,
            }
        })
    }
}

const REFUSED: &str = "that address is not allowed";

pub async fn destination(url: &str) -> Result<Destination, String> {
    let url = Url::parse(url.trim()).map_err(|_| "the URL is not valid".to_string())?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https URLs are allowed".to_string());
    }
    let block_private = laravel::config().section::<Outbound>().block_private_networks;
    let allowed = |address: IpAddr| match reach(address) {
        Reach::Public => true,
        Reach::Private => !block_private,
        Reach::Forbidden => false,
    };
    let (name, addresses) = match url.host() {
        Some(Host::Ipv4(address)) => {
            return match allowed(address.into()) {
                true => Ok(Destination { pin: None }),
                false => Err(REFUSED.to_string()),
            };
        }
        Some(Host::Ipv6(address)) => {
            return match allowed(address.into()) {
                true => Ok(Destination { pin: None }),
                false => Err(REFUSED.to_string()),
            };
        }
        Some(Host::Domain(name)) => {
            let port = url.port_or_known_default().unwrap_or(80);
            // A name that does not resolve is pinned to nothing, so it cannot resolve later.
            let found = tokio::net::lookup_host((name, port))
                .await
                .map(Iterator::collect::<Vec<_>>)
                .unwrap_or_default();
            (name.to_string(), found)
        }
        None => return Err("the URL names no host".to_string()),
    };
    match addresses.iter().all(|socket| allowed(socket.ip())) {
        true => Ok(Destination {
            pin: Some((name, addresses)),
        }),
        false => Err(REFUSED.to_string()),
    }
}
