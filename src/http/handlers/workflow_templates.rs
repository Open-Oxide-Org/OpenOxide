use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::workflows::CreateWorkflowFromTemplate;
use crate::http::handlers::workflows;
use crate::models::User;

/// Creates a workflow seeded with a template's trigger and graph.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<CreateWorkflowFromTemplate>,
) -> laravel::Result<Redirect> {
    let Ok(template) = serde_json::from_value::<workflow::TemplateId>(form.template.into()) else {
        invalid!(template => "That is not a workflow template.");
    };
    let export = match template.build(form.service_id) {
        Ok(export) => export,
        Err(error) => invalid!(service_id => error.to_string()),
    };
    let workflow = actions::workflows::create_from_export(&user, export).await?;

    AuditRecorded::emit(
        &user,
        "workflow.created",
        "deployments",
        "workflow",
        Some(&workflow.name),
        None,
    )
    .await;

    Ok(redirect!(workflows::show, workflow.id).with("status", "Workflow created from template."))
}
