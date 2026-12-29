//! Listening sockets and who holds them, from `ss` and `ps`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::OsCli;
use crate::exec::{CommandExecutor, ExecResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketProtocol {
    Tcp,
    Udp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListeningSocket {
    pub protocol: SocketProtocol,
    pub address: String,
    pub port: u16,
    /// The process holding the socket; absent when the host would not say.
    pub process: Option<String>,
    pub pid: Option<u32>,
    pub user: Option<String>,
}

/// Sockets in `ss -H -ltnu[p]` output (`Netid State Recv-Q Send-Q Local:Port Peer:Port [users:(…)]`).
pub fn parse_sockets(output: &str) -> Vec<ListeningSocket> {
    let mut sockets: Vec<ListeningSocket> = output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let protocol = match fields.next()? {
                "tcp" => SocketProtocol::Tcp,
                "udp" => SocketProtocol::Udp,
                _ => return None,
            };
            let local = fields.nth(3)?;
            let (address, port) = local.rsplit_once(':')?;
            let (process, pid) = socket_process(line).unzip();
            Some(ListeningSocket {
                protocol,
                address: address.trim_matches(['[', ']']).to_string(),
                port: port.parse().ok()?,
                process,
                pid,
                user: None,
            })
        })
        .collect();
    // Among the sockets sharing an address, one that names its process comes first and is kept.
    sockets.sort_by(|a, b| {
        (a.port, a.protocol as u8, &a.address, a.pid.is_none(), a.pid).cmp(&(
            b.port,
            b.protocol as u8,
            &b.address,
            b.pid.is_none(),
            b.pid,
        ))
    });
    sockets.dedup_by(|a, b| (a.port, a.protocol, &a.address) == (b.port, b.protocol, &b.address));
    sockets
}

/// The process to name from `users:(("nginx",pid=812,fd=6),("nginx",pid=813,fd=6))`: the oldest,
/// passing over init, which only holds a socket it activates for another.
fn socket_process(line: &str) -> Option<(String, u32)> {
    let (_, users) = line.split_once("users:((")?;
    users
        .split("),(")
        .filter_map(|entry| {
            let (name, rest) = entry.strip_prefix('"')?.split_once("\",pid=")?;
            let pid = rest.split([',', ')']).next()?.parse().ok()?;
            Some((name.to_string(), pid))
        })
        .min_by_key(|(_, pid)| (*pid == 1, *pid))
}

/// `pid user` lines.
pub fn parse_users(output: &str) -> HashMap<u32, String> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?.parse().ok()?, fields.next()?.to_string()))
        })
        .collect()
}

/// Every listening socket with its process and that process's user; the users are best effort.
pub async fn read_sockets(executor: &CommandExecutor) -> ExecResult<Vec<ListeningSocket>> {
    let network = OsCli::new(executor).network();
    let mut sockets = parse_sockets(&network.listen_ports_with_process().run().await?.stdout);
    let mut pids: Vec<u32> = sockets.iter().filter_map(|socket| socket.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    // A process that has exited fails the whole `ps` on some hosts.
    if !pids.is_empty()
        && let Ok(output) = OsCli::new(executor).network().process_users(&pids).run().await
    {
        let users = parse_users(&output.stdout);
        for socket in &mut sockets {
            socket.user = socket.pid.and_then(|pid| users.get(&pid).cloned());
        }
    }
    Ok(sockets)
}
