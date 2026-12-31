//! Fixed, read-only test actions. No probe takes text, so none can become a shell.

use std::time::{Duration, Instant};

use agent_proto::transport::LinkPath;
use laravel::prelude::*;
use os::OsCli;
use serde::{Deserialize, Serialize};

use crate::models::{Server, ServerTransport};
use crate::services::server::executor::{Route, ServerExecutor};

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum ProbeKind {
    /// A read-only call over the server's own transport.
    Ping,
    /// The same call over SSH, whatever the server is set to.
    Ssh,
    /// The same call from a queued job, which a process without the link sends by mailbox.
    Queued,
    /// A test event on the admin's private channel.
    Broadcast,
    /// A job that does nothing.
    TestJob,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub ms: u64,
    pub transport: &'static str,
    pub path: Option<&'static str>,
    pub rtt_ms: Option<u64>,
}

/// Asks the server whether `/` is a directory and times it: `test` is on the host's exec
/// allow-list, and the call changes nothing.
pub async fn call(server: &Server, kind: ProbeKind) -> Result<Report, String> {
    let mut server = server.clone();
    if kind == ProbeKind::Ssh {
        // Only this copy is changed; nothing is saved.
        server.transport = ServerTransport::Ssh;
    }
    let executor = ServerExecutor::new(&server)?;
    let link = match executor.route() {
        Route::Agent => Some(executor.agent_client().await),
        Route::Ssh => None,
    };
    let transport = match &link {
        Some(Some(_)) => "agent_rpc",
        Some(None) => "mailbox",
        None => "ssh_fallback",
    };
    let path = link.flatten().and_then(|client| client.path());

    let started = Instant::now();
    let commands = executor.builders(TIMEOUT);
    OsCli::new(&commands)
        .dir("/")
        .exists()
        .run()
        .await
        .map_err(|error| error.to_string())?;

    Ok(Report {
        ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        transport,
        path: path.as_ref().map(|(path, _)| path_name(path)),
        rtt_ms: path
            .as_ref()
            .map(|(_, rtt)| u64::try_from(rtt.as_millis()).unwrap_or(u64::MAX)),
    })
}

pub fn path_name(path: &LinkPath) -> &'static str {
    match path {
        LinkPath::Direct(_) => "direct",
        LinkPath::Relay(_) => "relay",
    }
}
