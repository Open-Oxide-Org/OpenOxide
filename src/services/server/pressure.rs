//! What a host is short of right now, asked of its agent on demand. Neither the panel nor the
//! agent keeps history for these readings.

use std::time::Duration;

use agent_proto::rpc::ServerMetricPoint;
use tokio::time::timeout;

use crate::models::Server;
use crate::services::server::executor::{Route, ServerExecutor};

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum PressureError {
    #[error("Connect the OpenOxide agent to view live pressure.")]
    AgentMissing,
    #[error("{0}")]
    Unavailable(String),
}

pub async fn read(server: &Server) -> Result<ServerMetricPoint, PressureError> {
    let executor = ServerExecutor::new(server).map_err(|_| PressureError::AgentMissing)?;
    if executor.route() != Route::Agent {
        return Err(PressureError::AgentMissing);
    }
    let client = executor
        .agent_client()
        .await
        .ok_or_else(|| PressureError::Unavailable("The agent link is not ready. Try again in a moment.".into()))?;
    let response = timeout(TIMEOUT, client.get_server_metrics())
        .await
        .map_err(|_| PressureError::Unavailable("The agent did not answer in time.".into()))?
        .map_err(|status| PressureError::Unavailable(status.message().to_string()))?;
    response
        .metrics
        .into_iter()
        .next_back()
        .ok_or_else(|| PressureError::Unavailable("The agent returned no reading.".into()))
}
