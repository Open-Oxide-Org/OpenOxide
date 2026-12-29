use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use laravel::context::Context;
use laravel::http::client;
use laravel::model::{create, update};
use laravel::queue::{Queueable, job};
use os::exec::CommandExecutor;
use os::exec::live::line_buffered_script;
use tokio_util::sync::CancellationToken;
use workflow::{
    CertificateAction, Checkpoint, DnsZoneAction, HttpMethod, NodeConfig, NodeExecutor, Outcome, PanelBackupAction,
    Port, ResourceTarget, ServiceAction, ServiceTask, StepResult, StepStatus, StepUpdate, WorkflowGraph, check_nesting,
};

use crate::actions;
use crate::actions::{backups, certificates, deployments, dns};
use crate::events::{AuditRecorded, RunLogSource};
use crate::http::handlers::projects::service_scalings;
use crate::http::handlers::projects::services::{ContainerOperation, load_authorized_service, operate_container};
use crate::jobs::run_schedule::{Finished, kill_on_host};
use crate::models::{
    Certificate, Deployment, DeploymentStatus, DnsProvider, DnsZone, InAppNotification, NotificationChannel,
    NotificationLevel, PanelBackup, Project, RunSignal, ScheduleStatus, Scope, Server, Service, ServiceBackup,
    ServicePolicy, ServiceStatus, User, Workflow, WorkflowRun, WorkflowRunStatus, WorkflowRunStep, WorkflowStepKind,
    WorkflowStepStatus, Workspace, can_use,
};
use crate::services::dns::Dns;
use crate::services::live_log::LiveLog;
use crate::services::log_files;
use crate::services::notifications::{self, NotificationEvent};
use crate::services::server::executor::ServerExecutor;

const CANCEL_POLL: Duration = Duration::from_secs(1);
const DEPLOY_POLL: Duration = Duration::from_secs(2);
const DEPLOY_LIMIT: Duration = Duration::from_secs(30 * 60);
const HTTP_LIMIT: Duration = Duration::from_secs(30);
const MAX_STEP_LOG_CHARS: usize = 50_000;
/// A sub-workflow cannot park, so it may only wait this long.
const NESTED_DELAY_LIMIT: Duration = Duration::from_secs(10 * 60);
const CHILD_STOP_LIMIT: Duration = Duration::from_secs(10);
const LONGEST_PARK: Duration = Duration::from_secs(365 * 24 * 3600);
/// A delay longer than this parks the run instead of holding a queue worker.
const INLINE_DELAY: Duration = Duration::from_secs(10);
const BACKUP_POLL: Duration = Duration::from_secs(2);
const BACKUP_LIMIT: Duration = Duration::from_secs(25 * 60);

#[derive(Queueable)]
pub struct RunWorkflow {
    pub run_id: u64,
}

// Its own queue: a run holds a worker slot while it waits for deploy and backup jobs.
#[job(queue = "workflows", timeout = 1.hours())]
impl RunWorkflow {
    pub async fn handle(self) -> laravel::Result<()> {
        let claimed = update!(WorkflowRun::query().filter(
            WorkflowRun::id.eq(self.run_id) & WorkflowRun::status.eq(WorkflowRunStatus::Queued)
        ) {
            status: WorkflowRunStatus::Running,
            updated_at: laravel::now(),
        })
        .await?;
        if claimed == 0 {
            return Ok(());
        }
        // A resumed run keeps the time it first started.
        update!(WorkflowRun::query().filter(
            WorkflowRun::id.eq(self.run_id) & WorkflowRun::started_at.is_null()
        ) {
            started_at: Some(laravel::now()),
        })
        .await?;
        let Some(mut task) = spawn_drive(self.run_id) else {
            return Err(laravel::Error::msg("the application is shutting down"));
        };
        let status = joined((&mut task.0).await)?;
        if status == WorkflowRunStatus::Waiting {
            return Ok(());
        }

        // The workflow may have been deleted while it ran, and its runs with it.
        let Some(run) = WorkflowRun::find(self.run_id).await? else {
            return Ok(());
        };
        let workflow = Workflow::query().find_or_fail(run.workflow_id).await?;
        let user = User::query().find_or_fail(workflow.user_id).await?;
        AuditRecorded::emit(
            &user,
            "workflow.executed",
            "deployments",
            "workflow",
            Some(&workflow.name),
            Some(&format!("{status:?}").to_lowercase()),
        )
        .await;
        if status == WorkflowRunStatus::Failed {
            announce_failure(&workflow, run.id).await;
        }

        Ok(())
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        let Some(run) = WorkflowRun::find(self.run_id).await? else {
            return Ok(());
        };
        if let Some(path) = &run.log_path {
            let _ = log_files::append(path, &format!("The worker failed: {error}\n")).await;
        }
        if actions::workflows::close_run(run.id, WorkflowRunStatus::Failed).await?
            && let Some(workflow) = Workflow::find(run.workflow_id).await?
        {
            announce_failure(&workflow, run.id).await;
        }

        Ok(())
    }
}

/// Drives a run on its own task: each level of nesting, and the deep futures of a deploy or a
/// rollback, then start on a fresh stack instead of overflowing the caller's and aborting the process.
fn spawn_drive(run_id: u64) -> Option<AbortOnDrop<laravel::Result<WorkflowRunStatus>>> {
    let context = Context::current()?;
    Some(AbortOnDrop(tokio::spawn(context.scope(drive(run_id)))))
}

fn joined(
    ended: Result<laravel::Result<WorkflowRunStatus>, tokio::task::JoinError>,
) -> laravel::Result<WorkflowRunStatus> {
    ended.unwrap_or_else(|error| Err(laravel::Error::msg(error.to_string())))
}

/// Walks a claimed run from its start, or from the checkpoint it parked at, until it ends or parks at
/// its next long delay. Boxed because a `RunWorkflow` node drives the run of its sub-workflow.
fn drive(run_id: u64) -> BoxFuture<'static, laravel::Result<WorkflowRunStatus>> {
    Box::pin(async move {
        let run = WorkflowRun::query().find_or_fail(run_id).await?;
        let workflow = Workflow::query().find_or_fail(run.workflow_id).await?;
        let mut user = User::query().find_or_fail(workflow.user_id).await?;
        // The run acts in the workflow's workspace, whichever one its owner has open. Never saved.
        user.active_workspace_id = match workflow.workspace_id {
            Some(id) => match Workspace::find(id).await? {
                Some(workspace) if workspace.role_of(user.id).await?.is_some() => Some(id),
                _ => None,
            },
            None => None,
        };
        update!(Workflow::query().filter(Workflow::id.eq(workflow.id)) {
            last_status: Some(WorkflowRunStatus::Running),
        })
        .await?;
        // Guessing at either would run steps twice or skip them, so an unreadable one fails the run.
        let graph: serde_json::Result<WorkflowGraph> = match run.graph.as_deref() {
            Some(stored) => serde_json::from_str(stored),
            None => Ok(workflow.graph.0.clone()),
        };
        let checkpoint: serde_json::Result<Option<Checkpoint>> =
            run.checkpoint.as_deref().map(serde_json::from_str).transpose();
        let (graph, checkpoint) = match (graph, checkpoint) {
            (Ok(graph), Ok(checkpoint)) => (graph, checkpoint),
            _ => {
                let executor = Executor {
                    run_id: run.id,
                    depth: run.depth,
                    graph: WorkflowGraph::default(),
                    workflow,
                    user,
                    log_path: run.log_path.clone().unwrap_or_default(),
                    streamed: Mutex::default(),
                };
                executor
                    .log("The stored state of this run cannot be read; nothing more was run.\n")
                    .await;
                actions::workflows::close_run(run.id, WorkflowRunStatus::Failed).await?;
                return Ok(WorkflowRunStatus::Failed);
            }
        };
        let executor = Executor {
            run_id: run.id,
            depth: run.depth,
            graph: graph.clone(),
            workflow: workflow.clone(),
            user,
            log_path: run.log_path.clone().unwrap_or_default(),
            streamed: Mutex::default(),
        };
        if checkpoint.is_some() {
            executor
                .log(&format!("Run #{} resumed after its delay.\n", run.id))
                .await;
        } else {
            create_steps(run.id, &graph).await?;
            executor
                .log(&format!("Run #{} of {} started.\n", run.id, workflow.name))
                .await;
        }
        executor.broadcast(None).await;

        let trigger = run
            .trigger_payload
            .as_deref()
            .and_then(|payload| serde_json::from_str(payload).ok())
            .unwrap_or_default();
        let outcome = workflow::run_from(&graph, trigger, checkpoint, &executor).await;
        let status = match outcome {
            Ok(Outcome::Finished(report)) => WorkflowRunStatus::from(report.status),
            Ok(Outcome::Waiting(waiting)) => {
                return executor.park(waiting).await;
            }
            Err(error) => {
                executor.log(&format!("{error}\n")).await;
                WorkflowRunStatus::Failed
            }
        };
        executor.finish(status).await
    })
}

async fn create_steps(run_id: u64, graph: &WorkflowGraph) -> laravel::Result<()> {
    WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run_id))
        .delete()
        .await?;
    for node in &graph.nodes {
        create!(WorkflowRunStep {
            workflow_run_id: run_id,
            node_id: node.id.as_str(),
            kind: WorkflowStepKind::from(node.config.kind()),
            status: WorkflowStepStatus::Pending,
        })
        .await?;
    }

    Ok(())
}

async fn announce_failure(workflow: &Workflow, run_id: u64) {
    let title = format!("Workflow {} failed", workflow.name);
    let body = format!("Run #{run_id} failed.");
    let url = format!("/workflows/{}", workflow.id);
    InAppNotification::push(
        workflow.user_id,
        workflow.workspace_id,
        NotificationLevel::Error,
        &title,
        &body,
        Some(&url),
    )
    .await;
    notifications::dispatch_alert(
        workflow.user_id,
        NotificationEvent::ScheduleFailure,
        &format!("[OpenOxide] {title}"),
        &body,
    )
    .await;
}

/// Runs a workflow's host-touching nodes with OpenOxide's services and records every step.
struct Executor {
    run_id: u64,
    /// How deep in sub-workflows the run is; only a top-level run parks at a delay.
    depth: i32,
    graph: WorkflowGraph,
    workflow: Workflow,
    user: User,
    log_path: String,
    /// Command steps whose output is already in the log.
    streamed: Mutex<HashSet<String>>,
}

impl Executor {
    async fn log(&self, text: &str) {
        if let Err(error) = log_files::append(&self.log_path, text).await {
            tracing::warn!(run_id = self.run_id, %error, "could not write the workflow log");
        }
    }

    async fn run_status(&self) -> laravel::Result<Option<WorkflowRunStatus>> {
        Ok(WorkflowRun::find(self.run_id).await?.map(|run| run.status))
    }

    /// Whether the run was cancelled or removed. A failed read does not stop it.
    async fn stopped(&self) -> bool {
        let signal = RunSignal::from_lookup(self.run_status().await);
        if signal == RunSignal::Unknown {
            tracing::warn!(run_id = self.run_id, "could not read the run's status; carrying on");
        }
        signal == RunSignal::Stopped
    }

    /// Resolves once the run was cancelled or removed.
    async fn cancelled(&self) {
        loop {
            tokio::time::sleep(CANCEL_POLL).await;
            if self.stopped().await {
                return;
            }
        }
    }

    async fn broadcast(&self, step: Option<(&str, StepStatus)>) {
        actions::workflows::broadcast_run(self.run_id, step).await;
    }

    /// Closes the run unless it was cancelled meanwhile, then updates the workflow.
    async fn finish(&self, status: WorkflowRunStatus) -> laravel::Result<WorkflowRunStatus> {
        let closed = update!(WorkflowRun::query().filter(
            WorkflowRun::id.eq(self.run_id) & WorkflowRun::status.is_in(WorkflowRunStatus::ACTIVE)
        ) {
            status: status,
            finished_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await?;
        let final_status = if closed == 0 {
            match self.run_status().await? {
                Some(current) => current,
                None => {
                    // Deleted mid-run: the log must not outlive it.
                    log_files::delete_all(vec![self.log_path.clone()]).await;
                    return Ok(status);
                }
            }
        } else {
            status
        };
        // It may have been paused or rescheduled while this ran.
        let Some(workflow) = Workflow::find(self.workflow.id).await? else {
            return Ok(final_status);
        };
        let next_run_at = actions::workflows::next_run_at(&workflow.trigger, workflow.enabled);
        update!(Workflow::query().filter(Workflow::id.eq(self.workflow.id)) {
            last_status: Some(final_status),
            last_run_at: Some(laravel::now()),
            next_run_at: next_run_at,
        })
        .await?;
        self.log(&format!("Run finished: {final_status:?}.\n").to_lowercase())
            .await;
        self.broadcast(None).await;

        Ok(final_status)
    }

    /// Stores where the run stopped and frees the worker; the scheduler wakes the run at `wake_at`.
    async fn park(&self, waiting: workflow::Waiting) -> laravel::Result<WorkflowRunStatus> {
        // Capped: adding an absurd delay would overflow the timestamp and panic.
        let wake_at = laravel::now() + Duration::from_secs(waiting.seconds).min(LONGEST_PARK);
        let checkpoint = serde_json::to_string(&waiting.checkpoint).unwrap_or_default();
        let parked = update!(WorkflowRun::query().filter(
            WorkflowRun::id.eq(self.run_id) & WorkflowRun::status.eq(WorkflowRunStatus::Running)
        ) {
            status: WorkflowRunStatus::Waiting,
            wake_at: Some(wake_at),
            checkpoint: Some(checkpoint.as_str()),
            updated_at: laravel::now(),
        })
        .await?;
        if parked == 0 {
            return Ok(self.run_status().await?.unwrap_or(WorkflowRunStatus::Cancelled));
        }
        update!(Workflow::query().filter(Workflow::id.eq(self.workflow.id)) {
            last_status: Some(WorkflowRunStatus::Waiting),
        })
        .await?;
        self.log(&format!(
            "⏸ {} waits {}s; the run resumes by itself.\n",
            waiting.node_id, waiting.seconds
        ))
        .await;
        self.broadcast(Some((&waiting.node_id, StepStatus::Waiting))).await;

        Ok(WorkflowRunStatus::Waiting)
    }

    async fn server(&self, server_id: Option<u64>) -> Result<Server, String> {
        let found = match server_id {
            None => return Err("Choose a server for this command.".to_string()),
            Some(id) => {
                let scope = Scope::of(self.workflow.user_id, self.workflow.workspace_id);
                Server::query()
                    .filter(Server::id.eq(id) & crate::workspace_servers!(scope))
                    .first_or_fail()
                    .await
            }
        };
        found.map_err(|_| "The server was not found in this workspace.".to_string())
    }

    async fn run_command(&self, node_id: &str, server_id: Option<u64>, command: &str, timeout_secs: u64) -> StepResult {
        let server = match self.server(server_id).await {
            Ok(server) => server,
            Err(error) => return StepResult::failed(error),
        };
        let executor = match ServerExecutor::new(&server) {
            Ok(executor) => executor.script_executor().await,
            Err(error) => Err(error),
        };
        let executor = match executor {
            Ok(executor) => executor,
            Err(error) => return StepResult::failed(error),
        };
        let pid_file = format!("/tmp/openoxide-workflow-{}-{node_id}.pid", self.run_id);
        let executor = match executor {
            CommandExecutor::Remote(remote) => CommandExecutor::Remote(Box::new(remote.with_job_pid_file(&pid_file))),
            other => other,
        };
        let token = CancellationToken::new();
        let live = LiveLog {
            paths: vec![self.log_path.clone()],
            notice: Some((self.workflow.user_id, RunLogSource::Workflow, self.run_id)),
            indent: "  ",
        };
        let finished = tokio::select! {
            result = live.follow(|sender| {
                let (program, args) = line_buffered_script(command);
                let (executor, token) = (&executor, &token);
                async move { executor.run_stream_cancelled(program, args, sender, token).await }
            }) => Finished::from_exec(result),
            () = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
                kill_on_host(&executor, &pid_file).await;
                Finished::failed_with(format!("The command timed out after {timeout_secs}s."))
            }
            () = self.cancelled() => {
                kill_on_host(&executor, &pid_file).await;
                Finished::failed_with("Cancelled.".to_string())
            }
        };
        // Without an exit code the channel may have closed with the command still running.
        if finished.exit_code.is_none() {
            kill_on_host(&executor, &pid_file).await;
        }
        // Without an exit code the message may not be among what was streamed.
        if finished.exit_code.is_some()
            && let Ok(mut streamed) = self.streamed.lock()
        {
            streamed.insert(node_id.to_string());
        }
        StepResult {
            success: finished.status == ScheduleStatus::Succeeded,
            output: finished.output,
            exit_code: finished.exit_code,
        }
    }

    async fn deploy(&self, node_id: &str, service_id: u64) -> StepResult {
        let Some(service) = Service::find(service_id).await.ok().flatten() else {
            return StepResult::failed("The service was not found.");
        };
        let owned = Project::find(service.project_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|project| can_use(&self.user, project.user_id, project.workspace_id));
        if !owned {
            return StepResult::failed("The service was not found in this workspace.");
        }
        let deployment = match deployments::start(&self.user, &service, None).await {
            Ok(deployment) => deployment,
            Err(error) => return StepResult::failed(format!("Could not start the deployment: {error}")),
        };
        self.record_deployment(node_id, deployment.id).await;
        let started = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(DEPLOY_POLL).await;
            if self.stopped().await {
                return StepResult::failed(format!("Cancelled; deployment #{} keeps running.", deployment.id));
            }
            let current = Deployment::find(deployment.id).await.ok().flatten();
            let Some(current) = current else {
                return StepResult::failed(format!("Deployment #{} disappeared.", deployment.id));
            };
            if current.status.is_finished() {
                let tail = log_files::tail(current.log_path.as_deref(), 4000).await;
                let output = format!("Deployment #{} {:?}.\n{tail}", current.id, current.status).to_lowercase();
                return StepResult {
                    success: current.status == DeploymentStatus::Succeeded,
                    output,
                    exit_code: None,
                };
            }
            if started.elapsed() > DEPLOY_LIMIT {
                return StepResult::failed(format!("Deployment #{} did not finish in time.", deployment.id));
            }
        }
    }

    /// Remembers which step started a deployment, so its events do not start this workflow again.
    async fn record_deployment(&self, node_id: &str, deployment_id: u64) {
        let saved = update!(WorkflowRunStep::query().filter(
            WorkflowRunStep::workflow_run_id.eq(self.run_id) & WorkflowRunStep::node_id.eq(node_id)
        ) {
            deployment_id: Some(deployment_id),
        })
        .await;
        if let Err(error) = saved {
            tracing::warn!(run_id = self.run_id, %error, "could not record the step's deployment");
        }
    }

    /// The service, if it belongs to this workflow's workspace.
    async fn workspace_service(&self, service_id: u64) -> Result<Service, StepResult> {
        let service = Service::find(service_id).await.ok().flatten();
        let Some(service) = service else {
            return Err(StepResult::failed("The service was not found."));
        };
        let owned = Project::find(service.project_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|project| can_use(&self.user, project.user_id, project.workspace_id));
        if owned {
            Ok(service)
        } else {
            Err(StepResult::failed("The service was not found in this workspace."))
        }
    }

    async fn service_control(&self, service_id: u64, action: ServiceAction) -> StepResult {
        let service = match self.workspace_service(service_id).await {
            Ok(service) => service,
            Err(failed) => return failed,
        };
        let (operation, status, past) = match action {
            ServiceAction::Start => (ContainerOperation::Start, ServiceStatus::Running, "started"),
            ServiceAction::Stop => (ContainerOperation::Stop, ServiceStatus::Stopped, "stopped"),
            ServiceAction::Restart => (ContainerOperation::Restart, ServiceStatus::Running, "restarted"),
        };
        let result = async {
            let (mut service, executor) =
                load_authorized_service(&self.user, service_id, ServicePolicy::update).await?;
            operate_container(&mut service, &executor, operation, status).await?;
            Ok::<_, laravel::Error>(service.name)
        }
        .await;
        match result {
            Ok(name) => StepResult::succeeded(format!("{name} {past}.")),
            Err(error) => StepResult::failed(format!("Could not change {}: {error}", service.name)),
        }
    }

    async fn resource_action(&self, node_id: &str, target: ResourceTarget) -> StepResult {
        match target {
            ResourceTarget::Certificate {
                id,
                action: CertificateAction::Renew,
            } => self.renew_certificate(id).await,
            ResourceTarget::DnsZone {
                id,
                action: DnsZoneAction::SyncRecords,
            } => self.sync_dns_zone(id).await,
            ResourceTarget::Service {
                id,
                action: ServiceTask::Rollback,
            } => self.rollback_service(node_id, id).await,
            ResourceTarget::PanelBackup {
                action: PanelBackupAction::Run,
            } => self.run_panel_backup().await,
        }
    }

    async fn renew_certificate(&self, id: u64) -> StepResult {
        let certificate = match Certificate::find(id).await {
            Ok(Some(certificate)) if can_use(&self.user, certificate.user_id, certificate.workspace_id) => certificate,
            _ => return StepResult::failed("The certificate was not found in this workspace."),
        };
        if !certificate.is_self_signed() {
            return StepResult::failed(format!(
                "{} is issued by a CA, so only its provider can renew it.",
                certificate.name
            ));
        }
        let name = certificate.name.clone();
        match certificates::regenerate(certificate).await {
            Ok(()) => StepResult::succeeded(format!("{name} renewed and queued for install.")),
            Err(error) => StepResult::failed(format!("Could not renew {name}: {error}")),
        }
    }

    async fn sync_dns_zone(&self, id: u64) -> StepResult {
        let Some(mut zone) = DnsZone::find(id).await.ok().flatten() else {
            return StepResult::failed("The DNS zone was not found.");
        };
        let provider = match DnsProvider::find(zone.dns_provider_id).await {
            Ok(Some(provider)) if can_use(&self.user, provider.user_id, provider.workspace_id) => provider,
            _ => return StepResult::failed("The DNS zone was not found in this workspace."),
        };
        let gateway = match laravel::resolve::<Dns>().await {
            Ok(gateway) => gateway,
            Err(error) => return StepResult::failed(format!("DNS is unavailable: {error}")),
        };
        let client = match gateway.client(&provider) {
            Ok(client) => client,
            Err(error) => return StepResult::failed(error.to_string()),
        };
        match dns::sync_records(&mut zone, client.as_ref()).await {
            Ok(Ok(count)) => StepResult::succeeded(format!("Synced {count} records for {}.", zone.name)),
            Ok(Err(error)) => StepResult::failed(format!("Record sync failed. {error}")),
            Err(error) => StepResult::failed(format!("Record sync failed. {error}")),
        }
    }

    /// Redeploys the newest good release older than the one running.
    async fn rollback_service(&self, node_id: &str, id: u64) -> StepResult {
        let service = match self.workspace_service(id).await {
            Ok(service) => service,
            Err(failed) => return failed,
        };
        let history = Deployment::query()
            .filter(Deployment::service_id.eq(service.id) & Deployment::status.eq(DeploymentStatus::Succeeded))
            .order_by(Deployment::id.desc())
            .get()
            .await
            .unwrap_or_default();
        let Some(source) = rollback_target(&history) else {
            return StepResult::failed(format!("{} has no earlier deployment to go back to.", service.name));
        };
        match deployments::rollback(&self.user, &service, source).await {
            Ok(rollback) => {
                self.record_deployment(node_id, rollback.id).await;
                StepResult::succeeded(format!(
                    "Rolling {} back to deployment #{} (queued as #{}).",
                    service.name, source.id, rollback.id
                ))
            }
            Err(error) => StepResult::failed(format!("Could not roll {} back: {error}", service.name)),
        }
    }

    async fn run_panel_backup(&self) -> StepResult {
        if !self.user.is_panel_admin().await.unwrap_or(false) {
            return StepResult::failed("Only a panel admin can back up the panel.");
        }
        let Some(backup) = PanelBackup::query().first().await.ok().flatten() else {
            return StepResult::failed("The panel backup has no destination yet.");
        };
        match backups::queue_panel(backup.id).await {
            Ok(()) => StepResult::succeeded("Panel backup queued."),
            Err(error) => StepResult::failed(format!("Could not queue the panel backup: {error}")),
        }
    }

    /// Queues every backup rule of the service and waits for each to finish.
    async fn backup_service(&self, service_id: u64) -> StepResult {
        let service = match self.workspace_service(service_id).await {
            Ok(service) => service,
            Err(failed) => return failed,
        };
        let rules = ServiceBackup::query()
            .filter(ServiceBackup::service_id.eq(service.id))
            .order_by(ServiceBackup::id.asc())
            .get()
            .await
            .unwrap_or_default();
        if rules.is_empty() {
            return StepResult::failed(format!("{} has no backup rule.", service.name));
        }
        let (mut lines, mut success) = (Vec::new(), true);
        for rule in rules {
            if let Err(error) = backups::queue_backup(rule.id).await {
                lines.push(format!("{}: not queued ({error})", rule.name));
                success = false;
                continue;
            }
            let started = tokio::time::Instant::now();
            let ended = loop {
                tokio::time::sleep(BACKUP_POLL).await;
                if self.stopped().await {
                    return StepResult::failed("Cancelled; the backup keeps running.");
                }
                let current = ServiceBackup::find(rule.id).await.ok().flatten();
                match current.and_then(|current| current.last_status) {
                    Some(status) if !ScheduleStatus::ACTIVE.contains(&status) => break Some(status),
                    _ if started.elapsed() > BACKUP_LIMIT => break None,
                    _ => {}
                }
            };
            match ended {
                Some(ScheduleStatus::Succeeded) => lines.push(format!("{}: backed up", rule.name)),
                Some(_) => {
                    lines.push(format!("{}: failed", rule.name));
                    success = false;
                }
                None => {
                    lines.push(format!("{}: did not finish in time", rule.name));
                    success = false;
                }
            }
        }
        StepResult {
            success,
            output: lines.join("\n"),
            exit_code: None,
        }
    }

    async fn swarm_scale(&self, service_id: u64, replicas: u32) -> StepResult {
        let service = match self.workspace_service(service_id).await {
            Ok(service) => service,
            Err(failed) => return failed,
        };
        match service_scalings::scale(&self.user, service.id, u64::from(replicas)).await {
            Ok(true) => StepResult::succeeded(format!("{} runs {replicas} replicas.", service.name)),
            Ok(false) => StepResult::succeeded(format!("{} is scaling to {replicas} replicas.", service.name)),
            Err(error) => StepResult::failed(format!("Could not scale {}: {error}", service.name)),
        }
    }

    /// Runs another workflow to its end inside this step, refusing a cycle or too deep a chain.
    async fn sub_workflow(&self, workflow_id: u64) -> StepResult {
        let target = Workflow::find(workflow_id)
            .await
            .ok()
            .flatten()
            .filter(|target| can_use(&self.user, target.user_id, target.workspace_id));
        let Some(target) = target else {
            return StepResult::failed("The workflow was not found in this workspace.");
        };
        let Ok(Some(parent)) = WorkflowRun::find(self.run_id).await else {
            return StepResult::failed("The run disappeared.");
        };
        let chain = match actions::workflows::lineage(&parent).await {
            Ok(chain) => chain,
            Err(error) => return StepResult::failed(format!("Could not read the run's parents: {error}")),
        };
        if let Err(error) = check_nesting(&chain, target.id) {
            return StepResult::failed(error.to_string());
        }
        if let Err(error) = target.graph.validate() {
            return StepResult::failed(format!("{} cannot run: {error}", target.name));
        }
        let child = match actions::workflows::create_sub_run(&parent, &target).await {
            Ok(child) => child,
            Err(error) => return StepResult::failed(format!("Could not start {}: {error}", target.name)),
        };
        self.log(&format!("  ↳ run #{} of {}\n", child.id, target.name)).await;

        let Some(mut task) = spawn_drive(child.id) else {
            return StepResult::failed("The application is shutting down.");
        };
        let ended = tokio::select! {
            ended = &mut task.0 => ended,
            () = self.cancelled() => {
                let _ = actions::workflows::cancel_run(child.id).await;
                // Let the child stop its own command on the server before this step returns.
                let _ = tokio::time::timeout(CHILD_STOP_LIMIT, &mut task.0).await;
                return StepResult::failed(format!("Cancelled; {} was stopped.", target.name));
            }
        };
        let ended = joined(ended);
        if ended.is_err() {
            let _ = actions::workflows::close_run(child.id, WorkflowRunStatus::Failed).await;
        }
        match ended {
            Ok(WorkflowRunStatus::Succeeded) => {
                StepResult::succeeded(format!("{} succeeded (run #{}).", target.name, child.id))
            }
            Ok(status) => StepResult::failed(format!("{} {status:?} (run #{}).", target.name, child.id).to_lowercase()),
            Err(error) => StepResult::failed(format!("{} failed: {error}", target.name)),
        }
    }

    async fn http_request(
        &self,
        method: HttpMethod,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> StepResult {
        let mut request = match method {
            HttpMethod::Get => client::get(url),
            HttpMethod::Post => client::post(url),
            HttpMethod::Put => client::put(url),
            HttpMethod::Patch => client::patch(url),
            HttpMethod::Delete => client::delete(url),
        }
        .timeout(HTTP_LIMIT);
        let body = body.filter(|body| !body.is_empty());
        let mut content_type = "application/json";
        for (name, value) in headers {
            // The body call sets the content type itself, so the author's goes through it.
            if body.is_some() && name.eq_ignore_ascii_case("content-type") {
                content_type = value;
            } else {
                request = request.header(name.as_str(), value.as_str());
            }
        }
        if let Some(body) = body {
            request = request.body(body.to_string(), content_type);
        }
        match request.await {
            Ok(response) => {
                let status = response.status();
                let text = response.text();
                let excerpt: String = text.chars().take(MAX_STEP_LOG_CHARS).collect();
                StepResult {
                    success: response.successful(),
                    output: format!("HTTP {}\n{excerpt}", status.as_u16()),
                    exit_code: None,
                }
            }
            Err(error) => StepResult::failed(format!("Request failed: {error}")),
        }
    }

    async fn notify(&self, channel_id: Option<u64>, title: &str, message: &str) -> StepResult {
        let Some(channel_id) = channel_id else {
            let url = format!("/workflows/{}", self.workflow.id);
            InAppNotification::push(
                self.user.id,
                self.workflow.workspace_id,
                NotificationLevel::Success,
                title,
                message,
                Some(&url),
            )
            .await;
            return StepResult::succeeded("Sent to the inbox.");
        };
        let channel = NotificationChannel::find(channel_id)
            .await
            .ok()
            .flatten()
            .filter(|channel| can_use(&self.user, channel.user_id, channel.workspace_id));
        let Some(channel) = channel else {
            return StepResult::failed("The notification channel was not found in this workspace.");
        };
        match notifications::send_to_channel(&channel, title, message).await {
            Ok(()) => StepResult::succeeded(format!("Sent to {}.", channel.name)),
            Err(error) => StepResult::failed(format!("Could not notify {}: {error}", channel.name)),
        }
    }
}

#[async_trait]
impl NodeExecutor for Executor {
    async fn execute(&self, node_id: &str, config: &NodeConfig) -> StepResult {
        match config {
            NodeConfig::RunCommand {
                server_id,
                command,
                timeout_secs,
            } => self.run_command(node_id, *server_id, command, *timeout_secs).await,
            NodeConfig::DeployService { service_id } => self.deploy(node_id, *service_id).await,
            NodeConfig::HttpRequest {
                method,
                url,
                headers,
                body,
            } => {
                let headers: Vec<(String, String)> = headers.clone().into_iter().collect();
                self.http_request(*method, url, &headers, body.as_deref()).await
            }
            NodeConfig::Notify {
                channel_id,
                title,
                message,
            } => self.notify(*channel_id, title, message).await,
            NodeConfig::ServiceControl { service_id, action } => self.service_control(*service_id, *action).await,
            NodeConfig::BackupService { service_id } => self.backup_service(*service_id).await,
            NodeConfig::SwarmScale { service_id, replicas } => self.swarm_scale(*service_id, *replicas).await,
            NodeConfig::RunWorkflow { workflow_id } => self.sub_workflow(*workflow_id).await,
            NodeConfig::ResourceAction { target } => self.resource_action(node_id, *target).await,
            NodeConfig::Trigger | NodeConfig::Condition { .. } | NodeConfig::Delay { .. } => {
                StepResult::succeeded(String::new())
            }
        }
    }

    async fn step_changed(&self, update: &StepUpdate) {
        let status = WorkflowStepStatus::from(update.status);
        let finished = !matches!(
            update.status,
            StepStatus::Running | StepStatus::Pending | StepStatus::Waiting
        );
        let started = update.status == StepStatus::Running;
        // Each change writes only the times it knows, so finishing a step keeps the time it started.
        let step = || {
            WorkflowRunStep::query().filter(
                WorkflowRunStep::workflow_run_id.eq(self.run_id) & WorkflowRunStep::node_id.eq(update.node_id.as_str()),
            )
        };
        let saved = if started {
            update!(step() {
                status: status,
                exit_code: update.exit_code,
                started_at: Some(laravel::now()),
                finished_at: None::<laravel::time::Timestamp>,
                updated_at: laravel::now(),
            })
            .await
        } else if finished {
            update!(step() {
                status: status,
                exit_code: update.exit_code,
                finished_at: Some(laravel::now()),
                updated_at: laravel::now(),
            })
            .await
        } else {
            update!(step() {
                status: status,
                exit_code: update.exit_code,
                updated_at: laravel::now(),
            })
            .await
        };
        if let Err(error) = saved {
            tracing::warn!(run_id = self.run_id, %error, "could not record the workflow step");
        }

        let kind = self
            .graph
            .node(&update.node_id)
            .map(|node| format!("{:?}", node.config.kind()))
            .unwrap_or_default();
        let line = match update.status {
            StepStatus::Running => format!("▶ {} ({kind})\n", update.node_id),
            StepStatus::Succeeded | StepStatus::Failed => {
                let mark = if update.status == StepStatus::Succeeded {
                    "✔"
                } else {
                    "✘"
                };
                let port = update.port.map(|port| match port {
                    Port::Next => "next",
                    Port::True => "true",
                    Port::False => "false",
                    Port::Error => "error",
                });
                let mut text = format!("{mark} {} → {}\n", update.node_id, port.unwrap_or("-"));
                let streamed = self
                    .streamed
                    .lock()
                    .is_ok_and(|mut streamed| streamed.remove(&update.node_id));
                if let Some(output) = update
                    .output
                    .as_deref()
                    .filter(|output| !streamed && !output.trim().is_empty())
                {
                    let excerpt: String = output.chars().take(MAX_STEP_LOG_CHARS).collect();
                    for line in excerpt.trim_end().lines() {
                        text.push_str("  ");
                        text.push_str(line);
                        text.push('\n');
                    }
                }
                text
            }
            StepStatus::Skipped => format!("– {} skipped\n", update.node_id),
            StepStatus::Waiting | StepStatus::Pending => String::new(),
        };
        self.log(&line).await;
        self.broadcast(Some((&update.node_id, update.status))).await;
    }

    fn delay_limit(&self) -> Option<Duration> {
        (self.depth == 0).then_some(INLINE_DELAY)
    }

    fn max_wait(&self) -> Option<Duration> {
        (self.depth > 0).then_some(NESTED_DELAY_LIMIT)
    }

    async fn is_cancelled(&self) -> bool {
        self.stopped().await
    }
}

/// A sub-workflow's task, stopped when the step waiting for it goes away.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// From successful deployments newest first, the one to redeploy: older than the release now
/// running, and neither a rollback itself nor a release an earlier rollback replaced.
fn rollback_target(history: &[Deployment]) -> Option<&Deployment> {
    let running = history.first()?;
    let running = running.rollback_of_id.unwrap_or(running.id);
    let replaced = |id: u64| {
        history
            .iter()
            .any(|later| later.rollback_of_id.is_some_and(|source| source < id && id < later.id))
    };
    history.iter().find(|release| {
        release.id < running && release.rollbackable && release.rollback_of_id.is_none() && !replaced(release.id)
    })
}
