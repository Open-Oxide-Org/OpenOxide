use laravel::auth::Authenticated;
use laravel::prelude::*;

use crate::actions;
use crate::events::AuditRecorded;
use crate::models::{AuditChange, User, Workflow, WorkflowPolicy};

/// Replaces the webhook URL's secret, so the old URL stops working at once.
pub async fn store(Authenticated(user): Authenticated<User>, workflow: Workflow) -> laravel::Result<Redirect> {
    user.authorize(WorkflowPolicy::update, &workflow).await?;

    let before = workflow.clone();
    let workflow = actions::workflows::rotate_webhook(workflow).await?;

    AuditRecorded::on(&user, "workflow.webhook_rotated", &workflow)
        .changes(AuditChange::between(&before, &workflow).await)
        .await;

    Ok(Redirect::back().with("status", "Webhook URL rotated."))
}
