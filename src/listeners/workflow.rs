use laravel::event::{Event, listener};
use workflow::{EventSubject, WorkflowEvent};

use crate::actions;
use crate::events::{AgentStale, BackupFailed, DeploymentFinished, GitPushed, ServiceDown};
use crate::models::{Project, Server, Service};

/// The workspace and resources a service's events belong to.
async fn service_subject(service_id: u64) -> Option<(u64, Option<u64>, EventSubject)> {
    let service = Service::find(service_id).await.ok().flatten()?;
    let project = Project::find(service.project_id).await.ok().flatten()?;
    let subject = EventSubject {
        service_id: Some(service.id),
        server_id: service.server_id,
        project_id: Some(project.id),
    };

    Some((project.user_id, project.workspace_id, subject))
}

#[listener]
pub async fn start_workflows_on_deploy(event: Event<DeploymentFinished>) {
    let Some((user_id, workspace_id, subject)) = service_subject(event.service_id).await else {
        return;
    };
    let workflow_event = WorkflowEvent::DeployFinished {
        subject,
        deployment_id: event.deployment_id,
        succeeded: event.status == "succeeded",
        summary: event.summary.clone(),
    };
    actions::workflows::trigger_event(user_id, workspace_id, &workflow_event).await;
}

#[listener]
pub async fn start_workflows_on_git_push(event: Event<GitPushed>) {
    let Some((user_id, workspace_id, subject)) = service_subject(event.service_id).await else {
        return;
    };
    let workflow_event = WorkflowEvent::GitPush {
        subject,
        branch: event.branch.clone(),
        commit: event.commit.clone(),
    };
    actions::workflows::trigger_event(user_id, workspace_id, &workflow_event).await;
}

#[listener]
pub async fn start_workflows_on_service_down(event: Event<ServiceDown>) {
    let Some((user_id, workspace_id, subject)) = service_subject(event.service_id).await else {
        return;
    };
    let workflow_event = WorkflowEvent::ServiceDown {
        subject,
        reason: event.reason.clone(),
    };
    actions::workflows::trigger_event(user_id, workspace_id, &workflow_event).await;
}

#[listener]
pub async fn start_workflows_on_backup_failed(event: Event<BackupFailed>) {
    let Some((user_id, workspace_id, subject)) = service_subject(event.service_id).await else {
        return;
    };
    let workflow_event = WorkflowEvent::BackupFailed {
        subject,
        backup_id: event.backup_id,
        output: event.output.clone(),
    };
    actions::workflows::trigger_event(user_id, workspace_id, &workflow_event).await;
}

#[listener]
pub async fn start_workflows_on_server_offline(event: Event<AgentStale>) {
    let Some(server) = Server::find(event.server_id).await.ok().flatten() else {
        return;
    };
    let workflow_event = WorkflowEvent::ServerOffline {
        server_id: server.id,
        reason: event.reason.clone(),
    };
    actions::workflows::trigger_event(server.user_id, server.workspace_id, &workflow_event).await;
}
