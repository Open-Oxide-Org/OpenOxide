//! Which manual bans would cut somebody off. fail2ban bans whatever it is told to, ignore list
//! included, so this is the only thing in the way. No I/O.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::fail2ban::parse_ban_ip;

/// The addresses a ban is checked against.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Protected {
    pub panel: Vec<IpAddr>,
    /// The server's own addresses.
    pub server: Vec<IpAddr>,
    /// Where the person asking connects from.
    pub admin: Option<IpAddr>,
    pub known_servers: Vec<IpAddr>,
    pub ssh_clients: Vec<IpAddr>,
}

/// Never banned, whatever the person says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BanRefusal {
    NotRoutable,
    Panel,
    Server,
    You,
}

/// Banned only once the person says they mean it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BanWarning {
    KnownServer,
    ConnectedSsh,
}

/// Loopback, unspecified, multicast, broadcast or link-local.
pub fn is_unroutable(ip: IpAddr) -> bool {
    let local = match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_link_local() || ip.is_broadcast() || ip.octets()[0] == 0,
        IpAddr::V6(ip) => ip.is_unicast_link_local(),
    };
    local || ip.to_canonical().is_loopback() || ip.is_unspecified() || ip.to_canonical().is_multicast()
}

pub fn check_ban(ip: IpAddr, protected: &Protected) -> Result<Option<BanWarning>, BanRefusal> {
    let ip = ip.to_canonical();
    let holds = |list: &[IpAddr]| list.iter().any(|held| held.to_canonical() == ip);
    if is_unroutable(ip) {
        return Err(BanRefusal::NotRoutable);
    }
    if holds(&protected.panel) {
        return Err(BanRefusal::Panel);
    }
    if holds(&protected.server) {
        return Err(BanRefusal::Server);
    }
    if protected.admin.is_some_and(|admin| admin.to_canonical() == ip) {
        return Err(BanRefusal::You);
    }
    if holds(&protected.known_servers) {
        return Ok(Some(BanWarning::KnownServer));
    }
    Ok(holds(&protected.ssh_clients).then_some(BanWarning::ConnectedSsh))
}

/// The addresses in `ip -o addr show` output.
pub fn parse_interface_addresses(output: &str) -> Vec<IpAddr> {
    output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            words.find(|word| matches!(*word, "inet" | "inet6"))?;
            parse_ban_ip(words.next()?.split('/').next()?)
        })
        .collect()
}

/// The peers in `ss -Htn state established` output (`Recv-Q Send-Q Local Peer`).
pub fn parse_peers(output: &str) -> Vec<IpAddr> {
    output
        .lines()
        .filter_map(|line| {
            let (address, _port) = line.split_whitespace().nth(3)?.rsplit_once(':')?;
            parse_ban_ip(address.trim_matches(['[', ']']).split('%').next()?)
        })
        .collect()
}
