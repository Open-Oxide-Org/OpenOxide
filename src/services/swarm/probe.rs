//! Port reachability between managed servers, over each server's transport.

use crate::models::Server;
use crate::services::server::executor::ServerExecutor;
use os::network::PortProbe;
use os::network::probe_port;

/// Whether `from` can open `addr:port`. The agent route needs a shell, because `nc` is not on its
/// program allow-list.
pub(super) async fn probe_from(from: &Server, addr: &str, port: u16) -> PortProbe {
    let executor = match ServerExecutor::new(from) {
        Ok(executor) => executor.script_executor().await,
        Err(error) => Err(error),
    };
    match executor {
        Ok(executor) => probe_port(&executor, addr, port).await,
        Err(error) => PortProbe::Unknown(error),
    }
}
