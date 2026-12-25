use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::invalid;
use workflow::WorkflowExport;

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::workflows::ImportWorkflow;
use crate::http::handlers::workflows;
use crate::models::User;

/// Creates a workflow from an exported JSON document.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<ImportWorkflow>,
) -> laravel::Result<Redirect> {
    let export = match WorkflowExport::parse(form.export) {
        Ok(export) => export,
        Err(error) => invalid!(export => error.to_string()),
    };
    let workflow = actions::workflows::create_from_export(&user, export).await?;

    AuditRecorded::emit(
        &user,
        "workflow.imported",
        "deployments",
        "workflow",
        Some(&workflow.name),
        None,
    )
    .await;

    Ok(redirect!(workflows::show, workflow.id).with("status", "Workflow imported."))
}
