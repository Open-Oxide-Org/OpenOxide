//! Whether one host can open a TCP port on another, asked from the host the executor runs on.
//!
//! UDP is not probed: silence means an open port and a dropping firewall alike.

use std::time::Duration;

use tokio::net::TcpStream;

use crate::OsCli;
use crate::exec::{CommandExecutor, ExecError};

/// A port that has not answered in this time counts as closed.
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// What a TCP probe found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortProbe {
    Open,
    Closed,
    /// The probe could not run, so it says nothing about the port.
    Unknown(String),
}

/// Probes `addr:port` from the executor's host. SSH asks sshd to dial it, so the host needs no tool
/// of its own; where forwarding is off, and over the agent, the host runs `nc`.
pub async fn probe_port(from: &CommandExecutor, addr: &str, port: u16) -> PortProbe {
    match from {
        CommandExecutor::Local(_) => dial(addr, port).await,
        #[cfg(feature = "ssh")]
        CommandExecutor::Remote(remote) => match forwarded(remote, addr, port).await {
            Some(found) => found,
            None => netcat(from, addr, port).await,
        },
        _ => netcat(from, addr, port).await,
    }
}

async fn dial(addr: &str, port: u16) -> PortProbe {
    match tokio::time::timeout(PROBE_TIMEOUT, TcpStream::connect((addr, port))).await {
        Ok(Ok(_)) => PortProbe::Open,
        Ok(Err(_)) | Err(_) => PortProbe::Closed,
    }
}

/// `None` when sshd refuses to forward (`AllowTcpForwarding no`, `PermitOpen`).
#[cfg(feature = "ssh")]
async fn forwarded(remote: &crate::exec::exec_remote::RemoteExecutor, addr: &str, port: u16) -> Option<PortProbe> {
    use russh::{ChannelOpenFailure, Error};

    let session = match remote.connect_fresh_session().await {
        Ok(session) => session,
        Err(error) => return Some(PortProbe::Unknown(error.to_string())),
    };
    let open = session.channel_open_direct_tcpip(addr, u32::from(port), "127.0.0.1", 0);
    match tokio::time::timeout(PROBE_TIMEOUT, open).await {
        Ok(Ok(channel)) => {
            let _ = channel.close().await;
            Some(PortProbe::Open)
        }
        Ok(Err(Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited))) => None,
        Ok(Err(Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed))) | Err(_) => Some(PortProbe::Closed),
        Ok(Err(error)) => Some(PortProbe::Unknown(error.to_string())),
    }
}

async fn netcat(from: &CommandExecutor, addr: &str, port: u16) -> PortProbe {
    match OsCli::new(from).network().port_open(addr, port.to_string()).run().await {
        Ok(output) if output.status.success() => PortProbe::Open,
        // `nc -z` exits 1 for a port it cannot open; a missing tool or refused sudo is not that.
        Err(ExecError::CommandFailed { code: Some(1), stderr }) if !stderr.contains("sudo:") => PortProbe::Closed,
        Ok(output) => PortProbe::Unknown(output.stderr),
        Err(error) => PortProbe::Unknown(error.to_string()),
    }
}
