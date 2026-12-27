use laravel::event::{Event, listener};

use crate::events::DeploymentFinished;
use crate::models::{InAppNotification, NotificationLevel, Project, Service};
use crate::services::notifications::{self, NotificationEvent};

#[listener]
pub async fn send_deployment_notifications(event: Event<DeploymentFinished>) {
    let subject = format!(
        "[OpenOxide] Deployment #{} {} ({})",
        event.deployment_id, event.status, event.service_name
    );

    let level = match event.status.as_str() {
        "succeeded" => NotificationLevel::Success,
        _ => NotificationLevel::Error,
    };
    InAppNotification::push(
        event.user_id,
        workspace_of(event.service_id).await,
        level,
        &format!(
            "Deployment #{} {} ({})",
            event.deployment_id, event.status, event.service_name
        ),
        &event.summary,
        Some(&format!("/services/{}", event.service_id)),
    )
    .await;
    let kind = if event.status == "succeeded" {
        NotificationEvent::AppDeploy
    } else {
        NotificationEvent::AppBuildError
    };
    let body = if event.status == "succeeded" {
        event.summary.clone()
    } else {
        notifications::deployment_alert_body(&event.summary, event.deployment_id)
    };
    notifications::dispatch_alert(event.user_id, kind, &subject, &body).await;
}

async fn workspace_of(service_id: u64) -> Option<u64> {
    let service = Service::find(service_id).await.ok().flatten()?;
    Project::find(service.project_id).await.ok().flatten()?.workspace_id
}
