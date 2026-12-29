//! Runs a package change in a systemd unit of its own and follows it to its end. The unit is not
//! a child of the agent or the SSH session, so nothing that happens to the panel can stop apt or
//! dnf half way; a worker that comes back finds the unit by name and carries on following it.

use std::time::Duration;

use agent_proto::rpc::UNIT_LOG_DIR;
use host_tasks::{PackageLaunch, PlanPackageChange, StartPackageUnit};
use laravel::model::update;
use laravel::queue::{Queueable, job};
use os::OsCli;
use os::exec::CommandExecutor;
use os::service::{RUN_STATE, UnitState, parse_unit_state};

use crate::actions::server_leases;
use crate::events::AuditRecorded;
use crate::models::{PackageRunStatus, Server, ServerPackageRun, User};
use crate::services::agent;
use crate::services::log_files::{self, LogKind};
use crate::services::log_watch;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::failure;
use crate::services::server::{self, package_tail, snapshot, tasks};

const CHUNK: u64 = 64 * 1024;
const POLL: Duration = Duration::from_millis(400);
/// The wait after an unanswered look, doubling while the host stays away.
const RETRY: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(5);
/// How often the follower renews its lease and says it is alive.
const HEARTBEAT: Duration = Duration::from_secs(10);
/// One job follows for this long, then hands over to the next.
const FOLLOW: Duration = Duration::from_secs(15 * 60);
pub const LEASE_SECONDS: i64 = 600;
/// An unfinished run nobody has touched for this long has lost its job.
const SILENT_SECONDS: u64 = 180;
/// How long a host may stay unreachable, or a run unstarted, before the panel stops waiting.
const GIVE_UP_SECONDS: u64 = 3 * 3600;

pub fn lease_owner(run_id: u64) -> String {
    format!("package-run-{run_id}")
}

/// Queues a new follower for every run whose job died, such as with the panel's own restart.
pub async fn resume_package_runs() -> laravel::Result<()> {
    let silent = ServerPackageRun::query()
        .filter(ServerPackageRun::status.is_in([PackageRunStatus::Queued, PackageRunStatus::Running]))
        .filter(ServerPackageRun::updated_at.lt(agent::seconds_ago(SILENT_SECONDS)))
        .get()
        .await?;
    for mut run in silent {
        let lost = run.status == PackageRunStatus::Queued && run.created_at < agent::seconds_ago(GIVE_UP_SECONDS);
        if lost {
            finish(&mut run, PackageRunStatus::Failed, None, "The run never started.").await?;
            continue;
        }
        update!(run {
            updated_at: laravel::now(),
        })
        .await?;
        RunPackageOperation { run_id: run.id }.dispatch().await?;
    }
    Ok(())
}

#[derive(Queueable)]
pub struct RunPackageOperation {
    pub run_id: u64,
}

#[job(timeout = 20.minutes())]
impl RunPackageOperation {
    pub async fn handle(self) -> laravel::Result<()> {
        let Some(mut run) = ServerPackageRun::find(self.run_id).await? else {
            return Ok(());
        };
        if run.status.is_finished() {
            return Ok(());
        }
        let held = server_leases::claim(run.server_id, &lease_owner(run.id), LEASE_SECONDS).await?;
        let server = Server::query().find_or_fail(run.server_id).await?;

        if run.status == PackageRunStatus::Queued {
            if !held {
                let message = "Another operation is running on this server. Retry when it finishes.";
                return finish(&mut run, PackageRunStatus::Failed, None, message).await;
            }
            if !start(&server, &mut run).await? {
                return Ok(());
            }
        }
        follow(&server, run).await
    }
}

fn host_log(run: &ServerPackageRun) -> String {
    format!("{UNIT_LOG_DIR}/{}.log", run.unit)
}

fn service_name(run: &ServerPackageRun) -> String {
    format!("{}.service", run.unit)
}

async fn note(run: &mut ServerPackageRun, text: &str) -> laravel::Result<()> {
    let path = LogKind::PackageRun.path(run.id);
    log_files::append(&path, text).await?;
    if run.log_path.is_none() {
        update!(run {
            log_path: Some(path.as_str()),
        })
        .await?;
    }
    Ok(())
}

/// Checks the host again and starts the unit; `false` when the run ended here.
async fn start(server: &Server, run: &mut ServerPackageRun) -> laravel::Result<bool> {
    let prepared: Result<(ServerExecutor, CommandExecutor, Option<PackageLaunch>), String> = async {
        let link = ServerExecutor::new(server)?;
        let executor = server::packages::executor(server).await?;
        let plan = PlanPackageChange {
            change: run.operation.into(),
            packages: run.packages.0.clone(),
            protected: server::protected_packages::rules(),
        };
        let launch = tasks::run_over(Some(&link), &executor, plan).await?;
        Ok((link, executor, launch))
    }
    .await;
    let (link, executor, launch) = match prepared {
        Ok(prepared) => prepared,
        Err(reason) => {
            note(run, &format!("{reason}\n")).await?;
            finish(run, PackageRunStatus::Failed, None, &reason).await?;
            return Ok(false);
        }
    };
    let Some(launch) = launch else {
        let message = "No security updates are pending.";
        note(run, &format!("{message}\n")).await?;
        finish(run, PackageRunStatus::Succeeded, Some(0), message).await?;
        return Ok(false);
    };

    // Only one job may start the unit, however many were queued for the run.
    let claimed = update!(ServerPackageRun::query().filter(
        ServerPackageRun::id.eq(run.id) & ServerPackageRun::status.eq(PackageRunStatus::Queued)
    ) {
        status: PackageRunStatus::Running,
        updated_at: laravel::now(),
    })
    .await?;
    if claimed == 0 {
        return Ok(false);
    }
    run.status = PackageRunStatus::Running;

    let shown = launch.args.join(" ");
    note(run, &format!("$ {} {shown}\n", launch.program)).await?;
    let task = StartPackageUnit {
        unit: run.unit.clone(),
        log_dir: UNIT_LOG_DIR.to_string(),
        launch,
    };
    if let Err(error) = tasks::run_over(Some(&link), &executor, task).await {
        // The link can drop after the host has already started it.
        if !matches!(
            unit_state(&executor, run).await,
            Ok(UnitState::Running | UnitState::Finished { .. })
        ) {
            note(run, &format!("{error}\n")).await?;
            let message = format!("The host did not start the operation: {error}");
            finish(run, PackageRunStatus::Failed, None, &message).await?;
            return Ok(false);
        }
    }
    Ok(true)
}

async fn unit_state(executor: &CommandExecutor, run: &ServerPackageRun) -> Result<UnitState, String> {
    let output = OsCli::new(executor)
        .service(service_name(run))
        .show(RUN_STATE)
        .run()
        .await
        .map_err(|error| failure(&error))?;
    Ok(parse_unit_state(&output.stdout))
}

/// How much of a chunk can be copied now without ending inside a character. An unfinished line
/// goes too, such as a progress line or a prompt, unless it ends outside ASCII: a character cut
/// in half reads as a replacement, so it waits for the rest.
fn flushable(chunk: &str, ended: bool) -> usize {
    let full = chunk.len() as u64 >= CHUNK;
    if (ended && !full) || chunk.ends_with(|last: char| last.is_ascii()) {
        return chunk.len();
    }
    match chunk.rfind(['\n', '\r']) {
        Some(end) => end + 1,
        None if full => chunk.trim_end_matches(char::REPLACEMENT_CHARACTER).len(),
        None => 0,
    }
}

/// Copies what the host's log has gained, for a host the panel cannot read the log from later.
async fn drain(executor: &CommandExecutor, run: &mut ServerPackageRun, ended: bool) -> laravel::Result<()> {
    if run.log_on_host {
        return Ok(());
    }
    loop {
        // An open page's tail copies too.
        run.host_offset = ServerPackageRun::query().find_or_fail(run.id).await?.host_offset;
        let read = OsCli::new(executor)
            .file(host_log(run))
            .read()
            .from_byte(run.host_offset.unsigned_abs())
            .max_bytes(CHUNK)
            .execute()
            .await;
        // Not written yet, or gone with a host that is about to be reported.
        let Ok(output) = read else {
            return Ok(());
        };
        let full = output.stdout.len() as u64 >= CHUNK;
        let keep = flushable(&output.stdout, ended);
        if keep == 0 {
            return Ok(());
        }
        let next = run.host_offset + i64::try_from(keep).unwrap_or(i64::MAX);
        if !package_tail::copy(run.id, run.host_offset, next, &output.stdout[..keep]).await? {
            // The rest of an ended unit's log is about to be deleted with it.
            if ended {
                continue;
            }
            return Ok(());
        }
        if !full {
            return Ok(());
        }
    }
}

async fn follow(server: &Server, mut run: ServerPackageRun) -> laravel::Result<()> {
    let deadline = tokio::time::Instant::now() + FOLLOW;
    let mut executor = None;
    let mut beat = tokio::time::Instant::now();
    let mut retry = RETRY;
    loop {
        if executor.is_none() {
            // The route can change while a run lasts, such as when the agent restarts.
            let server = Server::query().find_or_fail(server.id).await?;
            executor = server::packages::executor(&server).await.ok();
        }
        let state = match &executor {
            Some(executor) => unit_state(executor, &run).await.ok(),
            None => None,
        };
        let mut wait = POLL;
        match (state, &executor) {
            (Some(UnitState::Running), Some(executor)) => {
                drain(executor, &mut run, false).await?;
                retry = RETRY;
            }
            (Some(UnitState::Finished { exit_code, success }), Some(executor)) => {
                drain(executor, &mut run, true).await?;
                let (status, message) = match success {
                    true => (PackageRunStatus::Succeeded, "Done.".to_string()),
                    false => (
                        PackageRunStatus::Failed,
                        format!("The package manager exited with {exit_code}; see the log."),
                    ),
                };
                finish(&mut run, status, Some(exit_code), &message).await?;
                clean_up(executor, &run).await;
                return Ok(());
            }
            (Some(UnitState::Missing), Some(executor)) => {
                drain(executor, &mut run, true).await?;
                let message = "The host no longer knows this operation (was it rebooted?). Check its packages there.";
                return finish(&mut run, PackageRunStatus::Failed, None, message).await;
            }
            _ => {
                executor = None;
                wait = retry;
                retry = (retry * 2).min(RETRY_MAX);
                if run.created_at < agent::seconds_ago(GIVE_UP_SECONDS) {
                    let message = "The panel lost contact with the host. The operation may still be running there.";
                    return finish(&mut run, PackageRunStatus::Failed, None, message).await;
                }
            }
        }

        if beat.elapsed() >= HEARTBEAT {
            beat = tokio::time::Instant::now();
            server_leases::claim(run.server_id, &lease_owner(run.id), LEASE_SECONDS).await?;
            update!(ServerPackageRun::query().filter(ServerPackageRun::id.eq(run.id)) {
                updated_at: laravel::now(),
            })
            .await?;
        }
        if tokio::time::Instant::now() >= deadline {
            RunPackageOperation { run_id: run.id }.dispatch().await?;
            return Ok(());
        }
        tokio::time::sleep(wait).await;
    }
}

async fn clean_up(executor: &CommandExecutor, run: &ServerPackageRun) {
    let os = OsCli::new(executor);
    let _ = os.service(service_name(run)).stop().run().await;
    // Only a failed unit is still loaded here; for any other this has nothing to do.
    let _ = os.service(service_name(run)).reset_failed().run().await;
    if !run.log_on_host {
        let _ = os.file(host_log(run)).delete().run().await;
    }
}

async fn finish(
    run: &mut ServerPackageRun,
    status: PackageRunStatus,
    exit_code: Option<i32>,
    message: &str,
) -> laravel::Result<()> {
    let ended = update!(ServerPackageRun::query().filter(
        ServerPackageRun::id.eq(run.id)
            & ServerPackageRun::status.is_in([PackageRunStatus::Queued, PackageRunStatus::Running])
    ) {
        status: status,
        exit_code: exit_code,
        message: Some(message),
        finished_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;
    if ended == 0 {
        return Ok(());
    }
    run.status = status;
    log_watch::touch(&LogKind::PackageRun.path(run.id)).await;
    server_leases::release(run.server_id, &lease_owner(run.id)).await?;
    snapshot::invalidate(run.server_id).await?;

    let server = Server::query().find_or_fail(run.server_id).await?;
    let user = User::query().find_or_fail(run.user_id).await?;
    let outcome = match status {
        PackageRunStatus::Succeeded => "succeeded",
        _ => "failed",
    };
    AuditRecorded::emit(
        &user,
        run.operation.audit_action(),
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&format!("{}: {outcome}", run.summary())),
    )
    .await;
    Ok(())
}

#[cfg(test)]
#[path = "run_package_operation_test.rs"]
mod tests;
