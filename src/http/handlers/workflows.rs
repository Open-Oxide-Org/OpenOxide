use laravel::auth::Authenticated;
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;
use serde::Serialize;
use workflow::{TemplateId, WorkflowGraph, WorkflowTrigger};

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::workflows::{SaveWorkflow, UpdateWorkflow};
use crate::models::{
    AuditChange, Certificate, Destination, DnsProvider, DnsZone, NotificationChannel, Project, Scope, Server, Service,
    ServiceBackup, ServiceKind, User, Workflow, WorkflowPolicy, WorkflowRun, WorkflowRunStep, Workspace,
};
use crate::services::log_files;

const SHOWN_RUNS: u64 = 50;

#[derive(Serialize)]
struct Option_ {
    id: u64,
    name: String,
    detail: Option<String>,
    /// What the panel needs to draw the service's own logo on a workflow card.
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<ServiceIcon>,
    /// A server's operating system, for its logo.
    #[serde(skip_serializing_if = "Option::is_none")]
    os_info: Option<String>,
    /// Where a service's backup rule sends its dumps, so a backup step can show that destination's logo.
    #[serde(skip_serializing_if = "Option::is_none")]
    backup: Option<BackupTarget>,
}

#[derive(Serialize)]
struct BackupTarget {
    destination: String,
    provider: String,
}

#[derive(Serialize)]
struct ServiceIcon {
    kind: ServiceKind,
    name: String,
    db_kind: Option<String>,
    image: Option<String>,
    repo_url: Option<String>,
    runtime: Option<String>,
    template_id: Option<String>,
    template_logo: Option<String>,
    compose_yaml: Option<String>,
}

#[derive(Serialize)]
struct RunView {
    #[serde(flatten)]
    run: WorkflowRun,
    steps: Vec<WorkflowRunStep>,
}

async fn workspace_projects(scope: Scope) -> laravel::Result<Vec<Project>> {
    Project::query()
        .filter(crate::in_workspace!(Project, scope))
        .get()
        .await
}

async fn service_options(projects: &[Project]) -> laravel::Result<Vec<Option_>> {
    let services = Service::query()
        .filter(Service::project_id.is_in(projects.iter().map(|project| project.id).collect::<Vec<_>>()))
        .order_by(Service::name.asc())
        .get()
        .await?;
    let backups = ServiceBackup::query()
        .filter(ServiceBackup::service_id.is_in(services.iter().map(|service| service.id).collect::<Vec<_>>()))
        .order_by(ServiceBackup::id.asc())
        .get()
        .await?;
    let destinations = Destination::query()
        .filter(
            Destination::id.is_in(
                backups
                    .iter()
                    .filter_map(|backup| backup.destination_id)
                    .collect::<Vec<_>>(),
            ),
        )
        .get()
        .await?;

    Ok(services
        .into_iter()
        .map(|service| {
            let backup = backups
                .iter()
                .filter(|backup| backup.service_id == service.id)
                .find_map(|backup| destinations.iter().find(|d| Some(d.id) == backup.destination_id))
                .map(|destination| BackupTarget {
                    destination: destination.name.clone(),
                    provider: destination.provider.clone(),
                });
            Option_ {
                id: service.id,
                detail: projects
                    .iter()
                    .find(|project| project.id == service.project_id)
                    .map(|project| project.name.clone()),
                icon: Some(ServiceIcon {
                    kind: service.kind,
                    name: service.name.clone(),
                    db_kind: service.db_kind,
                    image: service.image,
                    repo_url: service.repo_url,
                    runtime: service.runtime,
                    template_id: service.template_id,
                    template_logo: service.template_logo,
                    compose_yaml: service.compose_yaml,
                }),
                backup,
                os_info: None,
                name: service.name,
            }
        })
        .collect())
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let scope = Workspace::active(&user).await?.scope();
    let workflows = Workflow::query()
        .filter(crate::in_workspace!(Workflow, scope))
        .order_by(Workflow::id.desc())
        .get()
        .await?;
    let services = service_options(&workspace_projects(scope).await?).await?;
    let templates: Vec<_> = TemplateId::ALL.into_iter().map(TemplateId::info).collect();

    Ok(inertia::render(
        "Workflows",
        props! { workflows => workflows, templates => templates, services => services },
    ))
}

pub async fn show(Authenticated(user): Authenticated<User>, workflow: Workflow) -> laravel::Result<Page> {
    user.authorize(WorkflowPolicy::view, &workflow).await?;
    let scope = Workspace::active(&user).await?.scope();

    let runs = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .order_by(WorkflowRun::id.desc())
        .limit(SHOWN_RUNS)
        .get()
        .await?;
    let run_ids: Vec<u64> = runs.iter().map(|run| run.id).collect();
    let mut steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.is_in(run_ids))
        .order_by(WorkflowRunStep::id.asc())
        .get()
        .await?;
    let runs: Vec<RunView> = runs
        .into_iter()
        .map(|run| {
            let (own, rest) = steps.drain(..).partition(|step| step.workflow_run_id == run.id);
            steps = rest;
            RunView { run, steps: own }
        })
        .collect();

    let servers: Vec<Option_> = Server::query()
        .filter(crate::workspace_servers!(scope))
        .order_by(Server::name.asc())
        .get()
        .await?
        .into_iter()
        .map(|server| Option_ {
            id: server.id,
            name: server.name,
            detail: Some(server.host),
            icon: None,
            os_info: server.os_info,
            backup: None,
        })
        .collect();
    let projects = workspace_projects(scope).await?;
    let services = service_options(&projects).await?;
    let projects: Vec<Option_> = projects
        .iter()
        .map(|project| Option_ {
            id: project.id,
            name: project.name.clone(),
            detail: None,
            icon: None,
            os_info: None,
            backup: None,
        })
        .collect();
    let workflows: Vec<Option_> = Workflow::query()
        .filter(crate::in_workspace!(Workflow, scope) & Workflow::id.ne(workflow.id))
        .order_by(Workflow::name.asc())
        .get()
        .await?
        .into_iter()
        .map(|other| Option_ {
            id: other.id,
            name: other.name,
            detail: other.description,
            icon: None,
            os_info: None,
            backup: None,
        })
        .collect();
    let channels: Vec<Option_> = NotificationChannel::query()
        .filter(crate::in_workspace!(NotificationChannel, scope))
        .order_by(NotificationChannel::name.asc())
        .get()
        .await?
        .into_iter()
        .map(|channel| Option_ {
            id: channel.id,
            name: channel.name,
            detail: Some(channel.kind),
            icon: None,
            os_info: None,
            backup: None,
        })
        .collect();

    let certificates: Vec<Option_> = Certificate::query()
        .filter(crate::in_workspace!(Certificate, scope))
        .order_by(Certificate::name.asc())
        .get()
        .await?
        .into_iter()
        .map(|certificate| Option_ {
            id: certificate.id,
            name: certificate.name,
            detail: certificate.domains,
            icon: None,
            os_info: None,
            backup: None,
        })
        .collect();
    let dns_providers = DnsProvider::query()
        .filter(crate::in_workspace!(DnsProvider, scope))
        .get()
        .await?;
    let dns_zones: Vec<Option_> = DnsZone::query()
        .filter(DnsZone::dns_provider_id.is_in(dns_providers.iter().map(|provider| provider.id).collect::<Vec<_>>()))
        .order_by(DnsZone::name.asc())
        .get()
        .await?
        .into_iter()
        .map(|zone| Option_ {
            id: zone.id,
            detail: dns_providers
                .iter()
                .find(|provider| provider.id == zone.dns_provider_id)
                .map(|provider| provider.provider_type.clone()),
            name: zone.name,
            icon: None,
            os_info: None,
            backup: None,
        })
        .collect();

    Ok(inertia::render(
        "WorkflowShow",
        props! {
            workflow => workflow,
            runs => runs,
            servers => servers,
            services => services,
            projects => projects,
            workflows => workflows,
            channels => channels,
            certificates => certificates,
            dns_zones => dns_zones,
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveWorkflow>,
) -> laravel::Result<Redirect> {
    let workflow = create!(Workflow {
        user_id: user.id,
        workspace_id: user.active_workspace_id,
        name: &form.name,
        description: form.description.as_deref(),
        trigger: WorkflowTrigger::Manual,
        graph: WorkflowGraph::starter(),
        enabled: true,
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "workflow.created",
        "deployments",
        "workflow",
        Some(&workflow.name),
        None,
    )
    .await;

    Ok(redirect!(show, workflow.id).with("status", "Workflow created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut workflow: Workflow,
    Valid(form): Valid<UpdateWorkflow>,
) -> laravel::Result<Redirect> {
    user.authorize(WorkflowPolicy::update, &workflow).await?;

    let name = form.name.present().cloned().unwrap_or_else(|| workflow.name.clone());
    let description = form
        .description
        .present()
        .cloned()
        .unwrap_or_else(|| workflow.description.clone());
    let enabled = form.enabled.present().copied().unwrap_or(workflow.enabled);
    let trigger = match form.trigger.present() {
        Some(value) => {
            let trigger = actions::workflows::parse_trigger(value.clone())?;
            actions::workflows::ensure_trigger_in_workspace(&user, &trigger).await?;
            trigger
        }
        None => workflow.trigger.0.clone(),
    };
    let graph = match form.graph.present() {
        Some(value) => actions::workflows::parse_graph(value.clone())?,
        None => workflow.graph.0.clone(),
    };
    let webhook_hash = match (&trigger, &workflow.webhook_hash) {
        (WorkflowTrigger::Webhook, Some(hash)) => Some(hash.clone()),
        (WorkflowTrigger::Webhook, None) => Some(actions::workflows::new_webhook_hash()),
        _ => None,
    };
    let next_run_at = actions::workflows::next_run_at(&trigger, enabled);

    let before = workflow.clone();
    update!(workflow {
        name: &name,
        description: description,
        enabled: enabled,
        trigger: trigger,
        graph: graph,
        webhook_hash: webhook_hash,
        next_run_at: next_run_at,
    })
    .await?;

    AuditRecorded::emit_changed(
        &user,
        "workflow.updated",
        "deployments",
        "workflow",
        Some(&workflow.name),
        None,
        AuditChange::between(&before, &workflow).await,
    )
    .await;

    Ok(Redirect::back().with("status", "Workflow saved."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, workflow: Workflow) -> laravel::Result<Redirect> {
    user.authorize(WorkflowPolicy::delete, &workflow).await?;
    let name = workflow.name.clone();
    let logs = actions::log_cleanup::workflow_runs(vec![workflow.id]).await?;
    workflow.delete().await?;
    log_files::delete_all(logs).await;

    AuditRecorded::emit(&user, "workflow.deleted", "deployments", "workflow", Some(&name), None).await;

    Ok(redirect!(index).with("status", "Workflow deleted."))
}
