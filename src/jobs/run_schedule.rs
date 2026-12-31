use std::collections::HashSet;
use std::time::Duration;

use laravel::db;
use laravel::model::update;
use laravel::queue::{Queueable, job};
use os::OsCli;
use os::docker::query::filter::{ContainerFilter, ContainerStatus};
use os::exec::live::line_buffered_script;
use os::exec::{CommandExecutor, ExecError, ExecOutput, ExecResult};
use tokio_util::sync::CancellationToken;

use crate::actions::recovery;
use crate::actions::schedules::{self, target_server};
use crate::events::{AuditRecorded, RunLogSource};
use crate::listeners;
use crate::models::{
    InAppNotification, NotificationLevel, Schedule, ScheduleRunRecord, ScheduleScope, ScheduleStatus, Server, Service,
    ServiceKind, User,
};
use crate::services::deploy::swarm::task_location::{Cluster, is_running, runs_tasks, service_tasks, stack_of};
use crate::services::host_store;
use crate::services::live_log::LiveLog;
use crate::services::log_files::{self, LogKind};
use crate::services::notifications::{self, NotificationEvent};
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm;

const MAX_OUTPUT_CHARS: usize = 4000;
/// What a run's log file keeps; the schedule row itself only shows the first `MAX_OUTPUT_CHARS`.
const MAX_LOG_CHARS: usize = 200_000;
const KEPT_RUNS: u64 = 100;
const CANCEL_POLL: Duration = Duration::from_secs(1);
const KILL_AFTER: Duration = Duration::from_secs(2);

#[derive(Queueable)]
pub struct RunSchedule {
    pub schedule_id: u64,
    pub run_id: String,
}

/// How a command ended.
pub struct Finished {
    pub status: ScheduleStatus,
    pub exit_code: Option<i32>,
    pub output: String,
}

impl Finished {
    pub fn failed_with(output: impl Into<String>) -> Self {
        Self::failed(output)
    }

    fn failed(output: impl Into<String>) -> Self {
        Self {
            status: ScheduleStatus::Failed,
            exit_code: None,
            output: output.into(),
        }
    }

    /// Combines per-node results: failed if any failed, the first non-zero exit code wins.
    pub fn merge(results: Vec<(String, Finished)>) -> Self {
        let failed = results
            .iter()
            .any(|(_, finished)| finished.status != ScheduleStatus::Succeeded);
        let exit_code = results
            .iter()
            .filter_map(|(_, finished)| finished.exit_code)
            .find(|code| *code != 0)
            .or_else(|| {
                results
                    .iter()
                    .all(|(_, finished)| finished.exit_code.is_some())
                    .then_some(0)
            });
        let output = results
            .iter()
            .map(|(node, finished)| format!("[{node}] {}", finished.output))
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            status: if failed {
                ScheduleStatus::Failed
            } else {
                ScheduleStatus::Succeeded
            },
            exit_code,
            output,
        }
    }

    pub fn from_exec(result: ExecResult<ExecOutput>) -> Self {
        match result {
            Ok(out) => Self {
                status: if out.status.success() {
                    ScheduleStatus::Succeeded
                } else {
                    ScheduleStatus::Failed
                },
                exit_code: out.status.code(),
                output: format!("{}\n{}", out.stdout, out.stderr).trim().to_string(),
            },
            Err(ExecError::CommandFailed { code, stderr }) => Self {
                status: ScheduleStatus::Failed,
                exit_code: code,
                output: stderr.trim().to_string(),
            },
            Err(error) => Self::failed(format!("Execution error: {error}")),
        }
    }
}

#[job(timeout = 10.minutes())]
impl RunSchedule {
    pub async fn handle(self) -> laravel::Result<()> {
        let claimed = update!(Schedule::query().filter(
            Schedule::id.eq(self.schedule_id)
                & Schedule::run_id.eq(self.run_id.as_str())
                & Schedule::last_status.eq(ScheduleStatus::Queued)
        ) {
            last_status: Some(ScheduleStatus::Running),
            updated_at: laravel::now(),
        })
        .await?;
        if claimed == 0 {
            return Ok(());
        }
        update!(ScheduleRunRecord::query().filter(
            ScheduleRunRecord::run_id.eq(self.run_id.as_str())
                & ScheduleRunRecord::status.eq(ScheduleStatus::Queued)
        ) {
            status: ScheduleStatus::Running,
            started_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await?;
        listeners::schedule_changed(self.schedule_id).await;
        let schedule = Schedule::query().find_or_fail(self.schedule_id).await?;

        let live = live_log(&schedule, &self.run_id).await?;

        let outcome = tokio::select! {
            outcome = Box::pin(run(&schedule, &self.run_id, &live)) => outcome?,
            never = recovery::run_heartbeat(&self.run_id) => match never {},
        };
        let Some(finished) = outcome else {
            return Ok(());
        };
        if !record(&self, &finished).await? {
            return Ok(());
        }

        let user = User::query().find_or_fail(schedule.user_id).await?;
        let succeeded = finished.status == ScheduleStatus::Succeeded;
        AuditRecorded::on(&user, "schedule.executed", &schedule)
            .detail(if succeeded { "succeeded" } else { "failed" })
            .await;
        if !succeeded {
            announce_failure(&schedule, &finished.output).await;
        }

        Ok(())
    }

    async fn failed(self, error: &laravel::Error) -> laravel::Result<()> {
        let finished = Finished::failed(error.to_string());
        if record(&self, &finished).await?
            && let Some(schedule) = Schedule::find(self.schedule_id).await?
        {
            announce_failure(&schedule, &finished.output).await;
        }

        Ok(())
    }
}

pub(crate) async fn announce_failure(schedule: &Schedule, output: &str) {
    let url = match (schedule.scope, schedule.service_id) {
        (ScheduleScope::Service, Some(id)) => format!("/services/{id}"),
        (ScheduleScope::Server, _) => "/servers".to_string(),
        _ => "/schedules".to_string(),
    };
    let title = format!("Schedule {} failed", schedule.name);
    InAppNotification::push(
        schedule.user_id,
        schedule.workspace_id,
        NotificationLevel::Error,
        &title,
        output,
        Some(&url),
    )
    .await;
    notifications::dispatch_alert(
        schedule.user_id,
        NotificationEvent::ScheduleFailure,
        &format!("[OpenOxide] {title}"),
        output,
    )
    .await;
}

/// Resolves once the run was cancelled or removed.
async fn cancelled(run_id: &str) {
    loop {
        tokio::time::sleep(CANCEL_POLL).await;
        let run = ScheduleRunRecord::query()
            .filter(ScheduleRunRecord::run_id.eq(run_id))
            .first()
            .await;
        match run {
            Ok(Some(run)) if run.status == ScheduleStatus::Running => {}
            Ok(_) => return,
            Err(error) => tracing::warn!(run_id, %error, "could not check for cancellation"),
        }
    }
}

async fn server_executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

/// The logs of the runs now starting, so their pages can read them before they end.
async fn live_log(schedule: &Schedule, run_id: &str) -> laravel::Result<LiveLog> {
    let records = ScheduleRunRecord::query()
        .filter(ScheduleRunRecord::run_id.eq(run_id) & ScheduleRunRecord::status.eq(ScheduleStatus::Running))
        .get()
        .await?;
    let server = target_server(schedule).await?;
    let mut paths = Vec::with_capacity(records.len());
    for record in records {
        let claimed = match &server {
            Some(server) => host_store::claim(server, LogKind::ScheduleRun, record.id).await,
            None => None,
        };
        let path = claimed.unwrap_or_else(|| LogKind::ScheduleRun.path(record.id));
        update!(ScheduleRunRecord::query().filter(ScheduleRunRecord::id.eq(record.id)) {
            log_path: Some(path.as_str()),
        })
        .await?;
        paths.push(path);
    }
    Ok(LiveLog {
        paths,
        notice: Some((schedule.user_id, RunLogSource::Schedule, schedule.id)),
        indent: "",
    })
}

/// `None` once cancelled.
async fn run(schedule: &Schedule, run_id: &str, live: &LiveLog) -> laravel::Result<Option<Finished>> {
    let failed = |reason: String| Ok(Some(Finished::failed(reason)));
    let Some(server) = target_server(schedule).await? else {
        return failed("The schedule has no server to run on.".to_string());
    };
    if let (Some(target), Some(service_id)) = (&schedule.service_name, schedule.service_id) {
        let service = Service::query().find_or_fail(service_id).await?;
        // A Swarm task runs on one node, which may not be the server the schedule names.
        let swarm = runs_tasks(&service);
        let targets = if swarm {
            swarm_task_executors(&service, target, &server, schedule.all_replicas).await
        } else {
            server_executor(&server)
                .await
                .map(|executor| vec![(server.name.clone(), executor)])
        };
        let targets = match targets {
            Ok(targets) => targets,
            Err(error) => return failed(error),
        };
        let all = swarm && schedule.all_replicas;
        let finished = tokio::select! {
            finished = run_on_targets(&targets, &service, target, schedule, run_id, all, live) => finished,
            () = cancelled(run_id) => {
                for (_, executor) in &targets {
                    kill_in_container(executor, run_id).await;
                }
                return Ok(None);
            }
        };
        if finished.exit_code.is_none() {
            // A timeout leaves the process running inside the container.
            for (_, executor) in &targets {
                kill_in_container(executor, run_id).await;
            }
        }
        return Ok(Some(finished));
    }

    let executor = match server_executor(&server).await {
        Ok(executor) => executor,
        Err(error) => return failed(error),
    };
    let script = schedule.script.as_deref().unwrap_or(&schedule.command);
    let pid_file = format!("/tmp/openoxide-schedule-{run_id}.pid");
    let executor = match executor {
        CommandExecutor::Remote(remote) => CommandExecutor::Remote(Box::new(remote.with_job_pid_file(&pid_file))),
        other => other,
    };
    let token = CancellationToken::new();
    let finished = tokio::select! {
        result = live.follow(|sender| {
            let (program, args) = line_buffered_script(script);
            let (executor, token) = (&executor, &token);
            async move { executor.run_stream_cancelled(program, args, sender, token).await }
        }) => Finished::from_exec(result),
        () = cancelled(run_id) => {
            kill_on_host(&executor, &pid_file).await;
            return Ok(None);
        }
    };
    if finished.exit_code.is_none() {
        kill_on_host(&executor, &pid_file).await;
    }
    Ok(Some(finished))
}

/// One executor per node running the service's task(s), labelled by node hostname: the first
/// running task's node, or every distinct one when the command must reach all replicas.
async fn swarm_task_executors(
    service: &Service,
    target: &str,
    server: &Server,
    all_replicas: bool,
) -> Result<Vec<(String, CommandExecutor)>, String> {
    let control = swarm::resolve(server).await?.control;
    let docker = swarm::docker(&control)?;
    let running: Vec<_> = service_tasks(&docker, service, Some(target))
        .await?
        .into_iter()
        .filter(is_running)
        .collect();
    if running.is_empty() {
        return Err(format!("No running task of {} was found in the Swarm.", service.name));
    }
    let cluster = Cluster::read(&docker, &control).await?;
    let stack = stack_of(service);
    let mut seen = HashSet::new();
    let mut executors = Vec::new();
    for task in running {
        let server = cluster
            .locate(&stack, &task)
            .await
            .server
            .ok_or_else(|| format!("Add node {} as a server to run schedules in its containers.", task.node))?;
        if !seen.insert(server.id) {
            continue;
        }
        executors.push((task.node, ServerExecutor::new(&server)?.script_executor().await?));
        if !all_replicas {
            break;
        }
    }
    Ok(executors)
}

/// Runs on every target in turn; with several, each result is labelled by its node and the run
/// fails when any node failed.
async fn run_on_targets(
    targets: &[(String, CommandExecutor)],
    service: &Service,
    target: &str,
    schedule: &Schedule,
    run_id: &str,
    all_replicas: bool,
    live: &LiveLog,
) -> Finished {
    let mut results = Vec::with_capacity(targets.len());
    for (node, executor) in targets {
        let finished = follow_containers(executor, service, target, schedule, run_id, all_replicas, live).await;
        results.push((node.clone(), finished));
    }
    if results.len() == 1 {
        return results.remove(0).1;
    }
    Finished::merge(results)
}

/// Signals the command's whole process group on the server.
pub async fn kill_on_host(executor: &CommandExecutor, pid_file: &str) {
    if let CommandExecutor::Remote(remote) = executor
        && let Err(error) = remote.kill_pid_file(pid_file).await
    {
        tracing::warn!(%error, "could not stop the cancelled command");
    }
}

async fn kill_in_container(executor: &CommandExecutor, run_id: &str) {
    let processes = OsCli::new(executor).process_api();
    if let Err(error) = processes.terminate_marked(&run_marker(run_id), KILL_AFTER).await {
        // `pgrep` also fails when the command has already exited.
        tracing::debug!(%error, "no cancelled container command to stop");
    }
}

fn run_marker(run_id: &str) -> String {
    format!("openoxide-run-{run_id}")
}

/// Runs the command with `docker exec` in the targeted container. A missing container is a failed
/// run; the command never falls back to the server.
pub async fn run_in_container(
    executor: &CommandExecutor,
    service: &Service,
    target: &str,
    schedule: &Schedule,
    run_id: &str,
) -> Finished {
    run_in_containers(executor, service, target, schedule, run_id, false).await
}

/// Like [`run_in_container`]; with `all` the command runs in every matching container of the
/// node (each Swarm replica placed there) instead of the first.
pub async fn run_in_containers(
    executor: &CommandExecutor,
    service: &Service,
    target: &str,
    schedule: &Schedule,
    run_id: &str,
    all: bool,
) -> Finished {
    let live = LiveLog::default();
    follow_containers(executor, service, target, schedule, run_id, all, &live).await
}

async fn follow_containers(
    executor: &CommandExecutor,
    service: &Service,
    target: &str,
    schedule: &Schedule,
    run_id: &str,
    all: bool,
    live: &LiveLog,
) -> Finished {
    let docker = OsCli::new(executor).docker();
    let label = |key: &str, value: String| ContainerFilter::Label(key.into(), value);
    let containers = docker.containers();
    let query = containers
        .ps()
        .filter(ContainerFilter::Status(ContainerStatus::Running));
    let query = match service.kind {
        ServiceKind::Compose if service.is_stack() => query.filter(label(
            "com.docker.swarm.service.name",
            format!("{}_{target}", service.id),
        )),
        // Compose stacks are started with `-p {service id}`.
        ServiceKind::Compose => query
            .filter(label("com.docker.compose.project", service.id.to_string()))
            .filter(label("com.docker.compose.service", target.to_string())),
        ServiceKind::App | ServiceKind::Database => query.filter(label("openoxide.service_id", service.id.to_string())),
    };
    let found = query.list().await;
    let found = match found {
        Ok(found) => found,
        Err(error) => return Finished::failed(format!("Could not list containers: {error}")),
    };
    let chosen = if all { &found[..] } else { found.get(..1).unwrap_or(&[]) };
    if chosen.is_empty() {
        return Finished::failed(format!("No running container was found for {target}."));
    }

    let mut results = Vec::with_capacity(chosen.len());
    for container in chosen {
        let exec = containers.exec(&container.id).shell_kind(schedule.shell_type.into());
        let finished = Finished::from_exec(if live.paths.is_empty() {
            exec.run_tracked(run_marker(run_id), &schedule.command).await
        } else {
            live.follow(|sender| exec.stream_tracked(run_marker(run_id), &schedule.command, sender))
                .await
        });
        results.push((container.id.chars().take(12).collect::<String>(), finished));
    }
    if results.len() == 1 {
        return results.remove(0).1;
    }
    Finished::merge(results)
}

/// Records the outcome unless the run was cancelled or a newer one has taken over the schedule.
async fn record(job: &RunSchedule, finished: &Finished) -> laravel::Result<bool> {
    let output: String = finished.output.chars().take(MAX_OUTPUT_CHARS).collect();
    let server = match Schedule::find(job.schedule_id).await? {
        Some(schedule) => target_server(&schedule).await?,
        None => None,
    };
    let recorded = db::transaction(async |_| {
        let recorded = update!(Schedule::query().filter(
            Schedule::id.eq(job.schedule_id)
                & Schedule::run_id.eq(job.run_id.as_str())
                & Schedule::last_status.is_in(ScheduleStatus::ACTIVE)
        ) {
            last_status: Some(finished.status),
            last_run_at: Some(laravel::now()),
            updated_at: laravel::now(),
        })
        .await?;
        if recorded > 0 {
            let kept = Schedule::query().find_or_fail(job.schedule_id).await?.log_path;
            // Only a log on a host is written again; a panel file may move to the host now.
            let current = kept.as_deref().filter(|path| host_store::parse(path).is_some());
            let path = log_files::save(server.as_ref(), LogKind::Schedule, job.schedule_id, current, &output).await?;
            if kept.as_deref() != Some(path.as_str()) {
                update!(Schedule::query().filter(Schedule::id.eq(job.schedule_id)) {
                    log_path: Some(path.as_str()),
                })
                .await?;
                log_files::delete(kept.as_deref()).await;
            }
        }
        Ok(recorded)
    })
    .await?;
    if recorded == 0 {
        return Ok(false);
    }
    let active = ScheduleRunRecord::query()
        .filter(
            ScheduleRunRecord::run_id.eq(job.run_id.as_str()) & ScheduleRunRecord::status.is_in(ScheduleStatus::ACTIVE),
        )
        .get()
        .await?;
    let log: String = finished.output.chars().take(MAX_LOG_CHARS).collect();
    schedules::finish_runs(active, finished.status, finished.exit_code, &log).await?;
    // After the runs close, so the page that reloads on this reads them finished.
    listeners::schedule_changed(job.schedule_id).await;

    let oldest_kept = ScheduleRunRecord::query()
        .filter(ScheduleRunRecord::schedule_id.eq(job.schedule_id))
        .order_by(ScheduleRunRecord::id.desc())
        .offset(KEPT_RUNS - 1)
        .first()
        .await?;
    if let Some(oldest) = oldest_kept {
        let stale = ScheduleRunRecord::query()
            .filter(ScheduleRunRecord::schedule_id.eq(job.schedule_id) & ScheduleRunRecord::id.lt(oldest.id))
            .get()
            .await?;
        log_files::delete_all(stale.iter().filter_map(|run| run.log_path.clone()).collect()).await;
        ScheduleRunRecord::query()
            .filter(ScheduleRunRecord::schedule_id.eq(job.schedule_id) & ScheduleRunRecord::id.lt(oldest.id))
            .delete()
            .await?;
    }

    Ok(true)
}
