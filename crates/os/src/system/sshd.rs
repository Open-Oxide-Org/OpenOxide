/// The ports `sshd -T` says the daemon listens on. A `ListenAddress` with its own port overrides
/// `Port`, so the listen addresses win when there are any.
pub fn parse_ports(config: &str) -> Vec<u16> {
    let values = |key: &'static str| {
        config.lines().filter_map(move |line| {
            let (name, value) = line.trim().split_once(' ')?;
            name.eq_ignore_ascii_case(key)
                .then(|| value.split_whitespace().next())?
        })
    };
    let mut ports: Vec<u16> = values("listenaddress")
        .filter_map(|address| address.rsplit_once(':')?.1.parse().ok())
        .collect();
    if ports.is_empty() {
        ports = values("port").filter_map(|port| port.parse().ok()).collect();
    }
    ports.sort_unstable();
    ports.dedup();
    ports
}

#[cfg(test)]
#[path = "sshd_test.rs"]
mod tests;
