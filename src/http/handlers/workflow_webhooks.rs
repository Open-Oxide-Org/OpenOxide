use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use serde_json::{Value, json};
use workflow::WorkflowTrigger;

use crate::actions;
use crate::http::dto::errors::ApiError;
use crate::models::{Workflow, WorkflowTriggerKind};

/// The public trigger of a webhook workflow: the unguessable hash in the URL is the credential.
pub async fn store(Params(hash): Params<String>, request: Request) -> laravel::Result<(StatusCode, Json<Value>)> {
    let workflow = Workflow::query()
        .filter(Workflow::webhook_hash.eq(Some(hash)) & Workflow::enabled.eq(true))
        .first()
        .await?
        .filter(|workflow| workflow.trigger.0 == WorkflowTrigger::Webhook)
        .ok_or_else(ApiError::not_found)?;
    let body = request
        .content()
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .unwrap_or(Value::Null);

    let run = actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Webhook, body).await?;

    Ok((StatusCode::ACCEPTED, Json(json!({ "run_id": run.id }))))
}
