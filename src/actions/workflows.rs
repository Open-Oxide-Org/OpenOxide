use std::collections::BTreeSet;

use laravel::db;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use workflow::{Resources, StepStatus, WorkflowEvent, WorkflowExport, WorkflowTrigger};

use crate::events::{StepSnapshot, WorkflowRunChanged};
use crate::http::dto::errors::ApiError;
use crate::jobs::RunWorkflow;
use crate::models::{
    Certificate, Deployment, DeploymentStatus, DnsProvider, DnsZone, NotificationChannel, Project, Scope, Server,
    Service, User, Workflow, WorkflowRun, WorkflowRunStatus, WorkflowRunStep, WorkflowStepStatus, WorkflowTriggerKind,
    Workspace,
};
use crate::services::log_files::{self, LogKind};

/// The secret segment of a webhook workflow's public URL.
pub fn new_webhook_hash() -> String {
    laravel::str::random(40)
}

/// The next minute the cron expression fires after now, read in `timezone` (UTC when `None`).
pub fn next_run_after_now(cron: &str, timezone: Option<&str>) -> Option<Timestamp> {
    let fields: Vec<&str> = cron.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields[..] else {
        return None;
    };
    let zone = timezone.filter(|zone| !zone.is_empty()).unwrap_or("UTC");
    let now = cronexpr::jiff::Timestamp::from_second(laravel::now().timestamp().as_second()).ok()?;
    // As the scheduler does (and crontab): restricting both day fields means either of them.
    let day_fields = if day != "*" && weekday != "*" {
        vec![(day, "*"), ("*", weekday)]
    } else {
        vec![(day, weekday)]
    };
    let next = day_fields
        .into_iter()
        .filter_map(|(day, weekday)| {
            let crontab = cronexpr::parse_crontab(&format!("{minute} {hour} {day} {month} {weekday} {zone}")).ok()?;
            Some(crontab.find_next(now).ok()?.timestamp().as_second())
        })
        .min()?;
    Timestamp::from_second(next).ok()
}

/// The `next_run_at` a workflow with this trigger has, if it is enabled.
pub fn next_run_at(trigger: &WorkflowTrigger, enabled: bool) -> Option<Timestamp> {
    match trigger {
        WorkflowTrigger::Schedule { cron, timezone } if enabled => next_run_after_now(cron, timezone.as_deref()),
        _ => None,
    }
}

/// The trigger kind a run of this workflow's own trigger records.
pub fn trigger_kind(trigger: &WorkflowTrigger) -> WorkflowTriggerKind {
    match trigger {
        WorkflowTrigger::Manual => WorkflowTriggerKind::Manual,
        WorkflowTrigger::Schedule { .. } => WorkflowTriggerKind::Schedule,
        WorkflowTrigger::Webhook => WorkflowTriggerKind::Webhook,
        WorkflowTrigger::DeployFinished { .. } => WorkflowTriggerKind::DeployFinished,
        WorkflowTrigger::GitPush { .. } => WorkflowTriggerKind::GitPush,
        WorkflowTrigger::ServiceDown { .. } => WorkflowTriggerKind::ServiceDown,
        WorkflowTrigger::BackupFailed { .. } => WorkflowTriggerKind::BackupFailed,
        WorkflowTrigger::ServerOffline { .. } => WorkflowTriggerKind::ServerOffline,
    }
}

/// Queues a run of every enabled workflow in the workspace whose trigger matches `event`. One
/// workflow that is busy or cannot run never holds back the rest.
pub async fn trigger_event(user_id: u64, workspace_id: Option<u64>, event: &WorkflowEvent) -> Vec<WorkflowRun> {
    let scope = Scope::of(user_id, workspace_id);
    let candidates = Workflow::query()
        .filter(Workflow::enabled.eq(true) & crate::in_workspace!(Workflow, scope))
        .get()
        .await
        .unwrap_or_default();
    let started_it = match starters_of(event).await {
        Ok(workflows) => workflows,
        Err(error) => {
            tracing::warn!(%error, "could not tell which workflow caused the event");
            return Vec::new();
        }
    };
    let mut queued = Vec::new();
    for workflow in candidates
        .into_iter()
        .filter(|workflow| event.matches(&workflow.trigger.0) && !started_it.contains(&workflow.id))
    {
        let kind = trigger_kind(&workflow.trigger.0);
        match queue_run(&workflow, kind, event.payload()).await {
            Ok(run) => queued.push(run),
            Err(error) => tracing::warn!(workflow_id = workflow.id, %error, "event workflow run was not queued"),
        }
    }

    queued
}

/// The workflows whose runs led to the deployment behind `event`, directly or through another
/// workflow's deployment. Starting one of them again would loop for ever.
async fn starters_of(event: &WorkflowEvent) -> laravel::Result<BTreeSet<u64>> {
    let mut next = match event {
        WorkflowEvent::DeployFinished { deployment_id, .. } => Some(*deployment_id),
        WorkflowEvent::ServiceDown { subject, .. } => match subject.service_id {
            Some(service_id) => Deployment::query()
                .filter(Deployment::service_id.eq(service_id))
                .order_by(Deployment::id.desc())
                .first()
                .await?
                .filter(|latest| latest.status == DeploymentStatus::Failed)
                .map(|latest| latest.id),
            None => None,
        },
        _ => None,
    };
    let mut workflows = BTreeSet::new();
    let mut seen = BTreeSet::new();
    while let Some(deployment_id) = next.take()
        && seen.insert(deployment_id)
    {
        let Some(step) = WorkflowRunStep::query()
            .filter(WorkflowRunStep::deployment_id.eq(deployment_id))
            .first()
            .await?
        else {
            break;
        };
        let Some(mut run) = WorkflowRun::find(step.workflow_run_id).await? else {
            break;
        };
        workflows.extend(lineage(&run).await?);
        // What started the outermost run may itself have been another workflow's deployment.
        for _ in 0..workflow::MAX_SUBWORKFLOW_DEPTH {
            let Some(parent) = run.parent_run_id else {
                break;
            };
            let Some(above) = WorkflowRun::find(parent).await? else {
                break;
            };
            run = above;
        }
        next = run
            .trigger_payload
            .as_deref()
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
            .and_then(|payload| payload.get("deployment_id")?.as_u64());
    }

    Ok(workflows)
}

/// Moves every waiting run whose `wake_at` has passed back to the queue. Claiming the row first
/// means two scheduler ticks never dispatch the same run twice.
pub async fn wake_due_runs() -> laravel::Result<usize> {
    let due = WorkflowRun::query()
        .filter(WorkflowRun::status.eq(WorkflowRunStatus::Waiting) & WorkflowRun::wake_at.le(laravel::now()))
        .get()
        .await?;
    let mut woken = 0;
    for run in due {
        // Claiming and dispatching commit together, so a failed dispatch leaves the run waiting.
        let dispatched = db::transaction_with_attempts(3, async |_| {
            let claimed = update!(WorkflowRun::query().filter(
                WorkflowRun::id.eq(run.id) & WorkflowRun::status.eq(WorkflowRunStatus::Waiting)
            ) {
                status: WorkflowRunStatus::Queued,
                wake_at: None::<Timestamp>,
                updated_at: laravel::now(),
            })
            .await?;
            if claimed > 0 {
                RunWorkflow { run_id: run.id }.dispatch().await?;
            }
            Ok(claimed > 0)
        })
        .await;
        match dispatched {
            Ok(dispatched) => woken += usize::from(dispatched),
            Err(error) => tracing::warn!(run_id = run.id, %error, "a waiting workflow run was not woken"),
        }
    }

    Ok(woken)
}

/// The workflows running above `run`, outermost first and including its own.
pub async fn lineage(run: &WorkflowRun) -> laravel::Result<Vec<u64>> {
    let mut chain = vec![run.workflow_id];
    let mut parent = run.parent_run_id;
    // Bounded by the nesting limit: a longer chain can only come from damaged rows.
    while let Some(id) = parent
        && chain.len() <= workflow::MAX_SUBWORKFLOW_DEPTH + 1
    {
        let Some(above) = WorkflowRun::find(id).await? else {
            break;
        };
        chain.insert(0, above.workflow_id);
        parent = above.parent_run_id;
    }

    Ok(chain)
}

/// Creates the run of a sub-workflow under `parent`; the calling node runs it in place.
pub async fn create_sub_run(parent: &WorkflowRun, workflow: &Workflow) -> laravel::Result<WorkflowRun> {
    let mut run = create!(WorkflowRun {
        workflow_id: workflow.id,
        status: WorkflowRunStatus::Running,
        trigger_kind: WorkflowTriggerKind::SubWorkflow,
        trigger_payload: Some(serde_json::json!({ "parent_run_id": parent.id }).to_string().as_str()),
        parent_run_id: Some(parent.id),
        depth: parent.depth + 1,
        graph: Some(serde_json::to_string(&workflow.graph.0)?.as_str()),
        started_at: Some(laravel::now()),
    })
    .await?;
    let path = LogKind::WorkflowRun.path(run.id);
    log_files::write(&path, "").await?;
    update!(run {
        log_path: Some(path.as_str())
    })
    .await?;

    Ok(run)
}

/// Queues a run, answering 409 while another is queued or running and 422 for a graph that cannot run.
pub async fn queue_run(
    workflow: &Workflow,
    kind: WorkflowTriggerKind,
    payload: serde_json::Value,
) -> laravel::Result<WorkflowRun> {
    if let Err(error) = workflow.graph.validate().and_then(|()| workflow.graph.check_limits()) {
        return Err(ApiError::response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "workflow_invalid",
            error.to_string(),
        ));
    }
    let workflow_id = workflow.id;
    let payload = payload.to_string();
    let graph = serde_json::to_string(&workflow.graph.0)?;

    db::transaction_with_attempts(3, async |_| {
        // Writing first serializes concurrent requests on both SQLite and Postgres.
        update!(Workflow::query().filter(Workflow::id.eq(workflow_id)) {
            updated_at: laravel::now(),
        })
        .await?;
        // A run older than the job timeout was lost with its worker and must not block forever.
        let stale = laravel::now() - 2.hours();
        let busy = WorkflowRun::query()
            .filter(
                WorkflowRun::workflow_id.eq(workflow_id)
                    & (WorkflowRun::status.is_in(WorkflowRunStatus::WORKING) & WorkflowRun::updated_at.gt(stale)
                        | WorkflowRun::status.eq(WorkflowRunStatus::Waiting)),
            )
            .exists()
            .await?;
        if busy {
            return Err(ApiError::response(
                StatusCode::CONFLICT,
                "workflow_run_in_progress",
                "A run of this workflow is already in progress.",
            ));
        }
        finish_active_runs(workflow_id, WorkflowRunStatus::Failed).await?;

        let mut run = create!(WorkflowRun {
            workflow_id: workflow_id,
            status: WorkflowRunStatus::Queued,
            trigger_kind: kind,
            trigger_payload: Some(payload.as_str()),
            graph: Some(graph.as_str()),
        })
        .await?;
        let path = LogKind::WorkflowRun.path(run.id);
        log_files::write(&path, "").await?;
        update!(Workflow::query().filter(Workflow::id.eq(workflow_id)) {
            last_status: Some(WorkflowRunStatus::Queued),
        })
        .await?;
        update!(run {
            log_path: Some(path.as_str())
        })
        .await?;
        RunWorkflow { run_id: run.id }.dispatch().await?;

        Ok(run)
    })
    .await
}

/// Cancels the queued, waiting or running run and every sub-workflow run under it; the workers
/// notice and stop. Answers 409 when nothing is active.
pub async fn cancel_run(run_id: u64) -> laravel::Result<WorkflowRun> {
    if !close_run(run_id, WorkflowRunStatus::Cancelled).await? {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "workflow_not_running",
            "This run is not active.",
        ));
    }

    WorkflowRun::query().find_or_fail(run_id).await
}

/// Ends an active run from outside its worker, with its unfinished steps and sub-workflow runs, and
/// tells the open pages. `false` when the run had already ended.
pub async fn close_run(run_id: u64, status: WorkflowRunStatus) -> laravel::Result<bool> {
    let closed = db::transaction_with_attempts(3, async |_| {
        let mut closed: Vec<u64> = Vec::new();
        let mut pending = vec![run_id];
        while let Some(id) = pending.pop() {
            let updated = update!(WorkflowRun::query()
                .filter(WorkflowRun::id.eq(id) & WorkflowRun::status.is_in(WorkflowRunStatus::ACTIVE)) {
                status: status,
                finished_at: Some(laravel::now()),
                updated_at: laravel::now(),
            })
            .await?;
            if updated > 0 {
                close_steps(id, status).await?;
                let run = WorkflowRun::query().find_or_fail(id).await?;
                update!(Workflow::query().filter(Workflow::id.eq(run.workflow_id)) {
                    last_status: Some(status),
                    last_run_at: Some(laravel::now()),
                })
                .await?;
                closed.push(id);
            }
            let children = WorkflowRun::query()
                .filter(WorkflowRun::parent_run_id.eq(id) & WorkflowRun::status.is_in(WorkflowRunStatus::ACTIVE))
                .get()
                .await?;
            pending.extend(children.into_iter().map(|child| child.id));
        }
        Ok(closed)
    })
    .await?;
    for id in &closed {
        broadcast_run(*id, None).await;
    }

    Ok(closed.contains(&run_id))
}

/// Pushes a run and its steps to the owner's open pages.
pub async fn broadcast_run(run_id: u64, step: Option<(&str, StepStatus)>) {
    let Ok(Some(run)) = WorkflowRun::find(run_id).await else {
        return;
    };
    let Ok(Some(workflow)) = Workflow::find(run.workflow_id).await else {
        return;
    };
    let steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run_id))
        .order_by(WorkflowRunStep::id.asc())
        .get()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|step| StepSnapshot {
            node_id: step.node_id,
            kind: step.kind,
            status: step.status,
            exit_code: step.exit_code,
            started_at: step.started_at,
            finished_at: step.finished_at,
        })
        .collect();
    let _ = WorkflowRunChanged {
        user_id: workflow.user_id,
        workspace_id: workflow.workspace_id,
        workflow_id: workflow.id,
        run_id,
        status: run.status,
        run_status: run.status,
        step_id: step.map(|(id, _)| id.to_string()),
        step_status: step.map(|(_, status)| WorkflowStepStatus::from(status)),
        wake_at: run.wake_at,
        started_at: run.started_at,
        finished_at: run.finished_at,
        steps,
    }
    .dispatch()
    .await;
}

async fn finish_active_runs(workflow_id: u64, status: WorkflowRunStatus) -> laravel::Result<()> {
    update!(WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow_id) & WorkflowRun::status.is_in(WorkflowRunStatus::WORKING)) {
        status: status,
        finished_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;

    Ok(())
}

/// A run closed from outside leaves no step unfinished: what was running is skipped when the run
/// was cancelled and failed otherwise, and what never started is skipped.
async fn close_steps(run_id: u64, status: WorkflowRunStatus) -> laravel::Result<()> {
    let interrupted = if status == WorkflowRunStatus::Failed {
        WorkflowStepStatus::Failed
    } else {
        WorkflowStepStatus::Skipped
    };
    for (from, to) in [
        (WorkflowStepStatus::Running, interrupted),
        (WorkflowStepStatus::Waiting, WorkflowStepStatus::Skipped),
        (WorkflowStepStatus::Pending, WorkflowStepStatus::Skipped),
    ] {
        update!(WorkflowRunStep::query()
            .filter(WorkflowRunStep::workflow_run_id.eq(run_id) & WorkflowRunStep::status.eq(from)) {
            status: to,
            finished_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await?;
    }

    Ok(())
}

/// The trigger a request sends, refusing a cron expression or time zone that could never fire.
pub fn parse_trigger(value: serde_json::Value) -> laravel::Result<WorkflowTrigger> {
    use laravel::validation::invalid;

    let Ok(trigger) = serde_json::from_value::<WorkflowTrigger>(value) else {
        invalid!(trigger => "That is not a trigger.");
    };
    if let WorkflowTrigger::Schedule { cron, timezone } = &trigger
        && next_run_after_now(cron, timezone.as_deref()).is_none()
    {
        invalid!(trigger => "Enter a valid five-field cron expression and time zone.");
    }

    Ok(trigger)
}

/// Refuses an event trigger aimed at a server, service or project outside the user's active workspace.
pub async fn ensure_trigger_in_workspace(user: &User, trigger: &WorkflowTrigger) -> laravel::Result<()> {
    let wanted = trigger.resources();
    if wanted.is_empty() {
        return Ok(());
    }
    let scope = Workspace::active(user).await?.scope();
    if let Some(problem) = foreign_resource(scope, wanted).await? {
        laravel::validation::invalid!(trigger => format!("This trigger points at {problem} that is not in the active workspace."));
    }

    Ok(())
}

/// The graph a request sends, refusing one that could not run.
pub fn parse_graph(value: serde_json::Value) -> laravel::Result<workflow::WorkflowGraph> {
    use laravel::validation::invalid;

    let Ok(graph) = serde_json::from_value::<workflow::WorkflowGraph>(value) else {
        invalid!(graph => "That is not a workflow graph.");
    };
    if let Err(error) = graph.validate().and_then(|()| graph.check_limits()) {
        invalid!(graph => error.to_string());
    }

    Ok(graph)
}

/// Gives the workflow a new webhook URL; the old one answers 404 from then on.
pub async fn rotate_webhook(mut workflow: Workflow) -> laravel::Result<Workflow> {
    if workflow.trigger.0 != WorkflowTrigger::Webhook {
        laravel::validation::invalid!(trigger => "Only a webhook workflow has a webhook URL.");
    }
    update!(workflow {
        webhook_hash: Some(new_webhook_hash()),
    })
    .await?;

    Ok(workflow)
}

/// The workflow as a portable export. The webhook secret and run history stay behind.
pub fn export_of(workflow: &Workflow) -> WorkflowExport {
    WorkflowExport::new(
        workflow.name.clone(),
        workflow.description.clone(),
        workflow.trigger.0.clone(),
        workflow.graph.0.clone(),
    )
}

/// Creates a workflow in the user's active workspace from an export or template. It refuses a graph
/// that could not run or one pointing at servers, services, channels or workflows outside the
/// workspace, gets its own webhook secret, and takes a free name when the export's is used.
pub async fn create_from_export(user: &User, export: WorkflowExport) -> laravel::Result<Workflow> {
    use laravel::validation::invalid;

    if let Err(error) = export.validate() {
        invalid!(export => error.to_string());
    }
    if let Err(error) = export.graph.check_limits() {
        invalid!(export => error.to_string());
    }
    let trigger = parse_trigger(serde_json::to_value(&export.trigger)?)?;
    let scope = Workspace::active(user).await?.scope();
    if let Some(problem) = foreign_resource(scope, export.resources()).await? {
        invalid!(export => format!("This workflow uses {problem} that is not in the active workspace."));
    }

    let name = free_name(scope, export.name.trim()).await?;
    let webhook_hash = (trigger == WorkflowTrigger::Webhook).then(new_webhook_hash);
    let next_run_at = next_run_at(&trigger, true);

    create!(Workflow {
        user_id: user.id,
        workspace_id: user.active_workspace_id,
        name: &name,
        description: export.description.as_deref(),
        trigger: trigger,
        graph: export.graph,
        enabled: true,
        webhook_hash: webhook_hash,
        next_run_at: next_run_at,
    })
    .await
}

async fn free_name(scope: Scope, wanted: &str) -> laravel::Result<String> {
    for attempt in 1.. {
        let candidate = if attempt == 1 {
            wanted.to_string()
        } else {
            format!("{wanted} ({attempt})")
        };
        let taken = Workflow::query()
            .filter(crate::in_workspace!(Workflow, scope) & Workflow::name.eq(candidate.as_str()))
            .exists()
            .await?;
        if !taken {
            return Ok(candidate);
        }
    }
    unreachable!("a free name is found within a bounded number of workflows")
}

/// Names the first kind of resource `wanted` holds that the workspace does not own.
async fn foreign_resource(scope: Scope, wanted: Resources) -> laravel::Result<Option<&'static str>> {
    let ids = |set: &std::collections::BTreeSet<u64>| set.iter().copied().collect::<Vec<u64>>();

    if !wanted.servers.is_empty() {
        let owned = Server::query()
            .filter(Server::id.is_in(ids(&wanted.servers)) & crate::workspace_servers!(scope))
            .count()
            .await?;
        if owned != wanted.servers.len() as u64 {
            return Ok(Some("a server"));
        }
    }
    if !wanted.projects.is_empty() {
        let owned = Project::query()
            .filter(Project::id.is_in(ids(&wanted.projects)) & crate::in_workspace!(Project, scope))
            .count()
            .await?;
        if owned != wanted.projects.len() as u64 {
            return Ok(Some("a project"));
        }
    }
    if !wanted.services.is_empty() {
        let projects: Vec<u64> = Project::query()
            .filter(crate::in_workspace!(Project, scope))
            .get()
            .await?
            .into_iter()
            .map(|project| project.id)
            .collect();
        let owned = Service::query()
            .filter(Service::id.is_in(ids(&wanted.services)) & Service::project_id.is_in(projects))
            .count()
            .await?;
        if owned != wanted.services.len() as u64 {
            return Ok(Some("a service"));
        }
    }
    if !wanted.channels.is_empty() {
        let owned = NotificationChannel::query()
            .filter(
                NotificationChannel::id.is_in(ids(&wanted.channels)) & crate::in_workspace!(NotificationChannel, scope),
            )
            .count()
            .await?;
        if owned != wanted.channels.len() as u64 {
            return Ok(Some("a notification channel"));
        }
    }
    if !wanted.workflows.is_empty() {
        let owned = Workflow::query()
            .filter(Workflow::id.is_in(ids(&wanted.workflows)) & crate::in_workspace!(Workflow, scope))
            .count()
            .await?;
        if owned != wanted.workflows.len() as u64 {
            return Ok(Some("a workflow"));
        }
    }
    if !wanted.certificates.is_empty() {
        let owned = Certificate::query()
            .filter(Certificate::id.is_in(ids(&wanted.certificates)) & crate::in_workspace!(Certificate, scope))
            .count()
            .await?;
        if owned != wanted.certificates.len() as u64 {
            return Ok(Some("a certificate"));
        }
    }
    if !wanted.dns_zones.is_empty() {
        let providers: Vec<u64> = DnsProvider::query()
            .filter(crate::in_workspace!(DnsProvider, scope))
            .get()
            .await?
            .into_iter()
            .map(|provider| provider.id)
            .collect();
        let owned = DnsZone::query()
            .filter(DnsZone::id.is_in(ids(&wanted.dns_zones)) & DnsZone::dns_provider_id.is_in(providers))
            .count()
            .await?;
        if owned != wanted.dns_zones.len() as u64 {
            return Ok(Some("a DNS zone"));
        }
    }

    Ok(None)
}
