use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use workflow::WorkflowExport;

use crate::actions;
use crate::models::{User, Workflow, WorkflowPolicy};

/// The workflow as portable JSON, without its webhook secret or run history.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    workflow: Workflow,
) -> laravel::Result<Json<WorkflowExport>> {
    user.authorize(WorkflowPolicy::view, &workflow).await?;

    Ok(Json(actions::workflows::export_of(&workflow)))
}
