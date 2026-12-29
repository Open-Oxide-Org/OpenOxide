use agent_proto::rpc::{ProcessSignal, Protection, SignalProcessRequest, SignalTarget};
use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::StatusCode;
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::processes::SignalProcess;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::processes::{self, ProcessError};

use super::processes::refusal;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Path((_, pid)): Path<(u64, u32)>,
    Valid(form): Valid<SignalProcess>,
) -> laravel::Result<StatusCode> {
    user.authorize(ServerPolicy::administer, &server).await?;
    if pid <= 1 {
        let message = format!(
            "Process {pid} is {} and cannot be signalled.",
            Protection::Init.reason()
        );
        return Err(refusal(ProcessError::Protected(message)));
    }

    let signal = ProcessSignal::from(form.signal);
    let detail = format!("SIG{} to {} ({pid})", signal.name(), form.name);
    let request = SignalProcessRequest {
        target: SignalTarget {
            pid,
            name: form.name,
            start_id: form.start_id,
        },
        signal,
    };
    processes::signal(&server, request).await.map_err(refusal)?;
    let detail: String = detail.chars().take(200).collect();
    AuditRecorded::emit(
        &user,
        "server.process_signalled",
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&detail),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}
