use laravel::http::Json;
use laravel::prelude::*;
use serde_json::{Value, json};

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::log_chunks::LogChunkQuery;
use crate::models::{User, Workflow, WorkflowPolicy, WorkflowRun, WorkflowTriggerKind};
use crate::services::log_files;

/// Starts a run now, whatever the workflow's own trigger is.
pub async fn store(Authenticated(user): Authenticated<User>, workflow: Workflow) -> laravel::Result<Redirect> {
    user.authorize(WorkflowPolicy::update, &workflow).await?;

    actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({ "user": user.email })).await?;

    Ok(Redirect::back().with("status", "Workflow run queued."))
}

/// Part of the run's output, read from its log file.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    run: WorkflowRun,
    Query(q): Query<LogChunkQuery>,
) -> laravel::Result<Json<Value>> {
    let workflow = Workflow::find_or_fail(run.workflow_id).await?;
    user.authorize(WorkflowPolicy::view, &workflow).await?;

    let chunk = log_files::chunk(run.log_path.as_deref(), q.at()).await;
    Ok(Json(json!({
        "id": run.id,
        "status": run.status,
        "text": chunk.text,
        "start": chunk.start,
        "offset": chunk.offset,
    })))
}

pub async fn cancel(Authenticated(user): Authenticated<User>, run: WorkflowRun) -> laravel::Result<Redirect> {
    let workflow = Workflow::find_or_fail(run.workflow_id).await?;
    user.authorize(WorkflowPolicy::update, &workflow).await?;

    actions::workflows::cancel_run(run.id).await?;

    AuditRecorded::emit(
        &user,
        "workflow.cancelled",
        "deployments",
        "workflow",
        Some(&workflow.name),
        None,
    )
    .await;

    Ok(Redirect::back().with("status", "Workflow run cancelled."))
}
