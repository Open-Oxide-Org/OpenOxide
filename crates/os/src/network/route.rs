//! Which subnets a host already uses, read from `ip route show` and `ip -o addr show`.

use ipnet::IpNet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkRoute {
    /// The subnet, with host bits cleared.
    pub destination: IpNet,
    pub interface: Option<String>,
}

/// Parses `ip route show`. The default route names no subnet and is left out.
pub fn parse_route_table(output: &str) -> Vec<NetworkRoute> {
    output
        .lines()
        // Indented lines continue a multipath route.
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter_map(|line| {
            let mut words = line.split_whitespace().peekable();
            words.next_if(|word| {
                matches!(
                    *word,
                    "unicast" | "local" | "broadcast" | "anycast" | "blackhole" | "unreachable" | "prohibit" | "throw"
                )
            });
            let destination = subnet(words.next()?)?;
            let interface = words.skip_while(|word| *word != "dev").nth(1).map(str::to_owned);
            Some(NetworkRoute { destination, interface })
        })
        .collect()
}

/// Parses `ip -o addr show` into the subnet each address belongs to.
pub fn parse_addresses(output: &str) -> Vec<NetworkRoute> {
    output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let interface = words.nth(1)?.trim_end_matches(':');
            words.find(|word| matches!(*word, "inet" | "inet6"))?;
            Some(NetworkRoute {
                destination: subnet(words.next()?)?,
                interface: Some(interface.to_owned()),
            })
        })
        .collect()
}

/// A CIDR, or a bare address as a single-host subnet.
fn subnet(text: &str) -> Option<IpNet> {
    text.parse::<IpNet>()
        .ok()
        .or_else(|| text.parse::<std::net::IpAddr>().ok().map(IpNet::from))
        .map(|network| network.trunc())
}
