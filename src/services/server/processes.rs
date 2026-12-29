//! The live process table of a server and the signals sent from it, through its agent only.
//! Nothing is stored or polled: each call asks the host once.

use std::time::Duration;

use agent_proto::rpc::{ProcessTable, SignalProcessRequest};
use agent_proto::{AgentClient, Code, Status};
use tokio::time::timeout;

use crate::models::Server;
use crate::services::server::executor::{Route, ServerExecutor};

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("Connect the OpenOxide agent to view live processes.")]
    AgentMissing,
    #[error("Update the OpenOxide agent on this server to view live processes.")]
    AgentOutdated,
    #[error("{0}")]
    Protected(String),
    #[error("{0}")]
    Gone(String),
    #[error("{0}")]
    Changed(String),
    #[error("{0}")]
    Unavailable(String),
}

impl From<Status> for ProcessError {
    fn from(status: Status) -> Self {
        let message = status.message().to_string();
        match status.code() {
            Code::Unimplemented => Self::AgentOutdated,
            Code::PermissionDenied => Self::Protected(message),
            Code::NotFound => Self::Gone(message),
            Code::FailedPrecondition => Self::Changed(message),
            _ => Self::Unavailable(message),
        }
    }
}

async fn agent(server: &Server) -> Result<AgentClient, ProcessError> {
    let executor = ServerExecutor::new(server).map_err(|_| ProcessError::AgentMissing)?;
    if executor.route() != Route::Agent {
        return Err(ProcessError::AgentMissing);
    }
    executor
        .agent_client()
        .await
        .ok_or_else(|| ProcessError::Unavailable("The agent link is not ready. Try again in a moment.".into()))
}

async fn answered<T>(call: impl Future<Output = Result<T, Status>>) -> Result<T, ProcessError> {
    let reply = timeout(TIMEOUT, call)
        .await
        .map_err(|_| ProcessError::Unavailable("The agent did not answer in time.".into()))?;
    Ok(reply?)
}

pub async fn list(server: &Server) -> Result<ProcessTable, ProcessError> {
    let client = agent(server).await?;
    answered(client.list_processes()).await
}

pub async fn signal(server: &Server, request: SignalProcessRequest) -> Result<(), ProcessError> {
    let client = agent(server).await?;
    answered(client.signal_process(request)).await
}
