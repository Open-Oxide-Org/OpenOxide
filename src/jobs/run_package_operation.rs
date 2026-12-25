//! Runs a package change in a systemd unit of its own and copies its output back. The unit is not
//! a child of the agent or the SSH session, so nothing that happens to the panel can stop apt or
//! dnf half way; a worker that comes back finds the unit by name and carries on following it.

use std::time::Duration;

use laravel::cache;
use laravel::model::update;
use laravel::queue::{Queueable, job};
use os::OsCli;
use os::exec::CommandExecutor;
use os::package::PackageCommand;
use os::service::{RUN_STATE, UnitState, parse_unit_state};

use crate::actions::server_leases;
use crate::events::AuditRecorded;
use crate::models::{PackageRunStatus, Server, ServerPackageRun, User};
use crate::services::agent;
use crate::services::log_files::{self, LogKind};
use crate::services::package_control;
use crate::services::server_inspection::{failure, updates_cache_key};

const HOST_LOG_DIR: &str = "/var/log/openoxide";
const CHUNK: u64 = 64 * 1024;
const POLL: Duration = Duration::from_secs(2);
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
    format!("{HOST_LOG_DIR}/{}.log", run.unit)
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
    let prepared: Result<(CommandExecutor, Option<PackageCommand>), String> = async {
        let executor = package_control::executor(server).await?;
        let manager = package_control::support(&executor).await?;
        let command = package_control::command(&executor, manager, run.operation, &run.packages.0).await?;
        Ok((executor, command))
    }
    .await;
    let (executor, command) = match prepared {
        Ok(prepared) => prepared,
        Err(reason) => {
            note(run, &format!("{reason}\n")).await?;
            finish(run, PackageRunStatus::Failed, None, &reason).await?;
            return Ok(false);
        }
    };
    let Some(command) = command else {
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

    let shown = command.args().join(" ");
    note(run, &format!("$ {} {shown}\n", command.program())).await?;
    if let Err(error) = launch(&executor, run, &command).await {
        // The reply can be lost after systemd has already started it.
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

async fn launch(executor: &CommandExecutor, run: &ServerPackageRun, command: &PackageCommand) -> Result<(), String> {
    let os = OsCli::new(executor);
    os.dir(HOST_LOG_DIR)
        .create()
        .run()
        .await
        .map_err(|error| failure(&error))?;
    let mut unit = os
        .service_api()
        .transient(run.unit.as_str(), command.program())
        .args(command.args().iter().cloned())
        .remain_after_exit()
        .append_output_to(host_log(run));
    for (key, value) in command.env() {
        unit = unit.setenv(*key, *value);
    }
    unit.run().await.map(drop).map_err(|error| failure(&error))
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

/// Copies what the host's log has gained. A running unit's last, unfinished line waits for the
/// next look, so a chunk never ends inside a character.
async fn drain(executor: &CommandExecutor, run: &mut ServerPackageRun, ended: bool) -> laravel::Result<()> {
    loop {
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
        let keep = match output.stdout.rfind('\n') {
            _ if ended && !full => output.stdout.len(),
            Some(newline) => newline + 1,
            None if full => output.stdout.len(),
            None => 0,
        };
        if keep == 0 {
            return Ok(());
        }
        let next = run.host_offset + i64::try_from(keep).unwrap_or(i64::MAX);
        let moved = update!(ServerPackageRun::query().filter(
            ServerPackageRun::id.eq(run.id) & ServerPackageRun::host_offset.eq(run.host_offset)
        ) {
            host_offset: next,
        })
        .await?;
        if moved == 0 {
            return Ok(());
        }
        run.host_offset = next;
        note(run, &output.stdout[..keep]).await?;
        if !full {
            return Ok(());
        }
    }
}

async fn follow(server: &Server, mut run: ServerPackageRun) -> laravel::Result<()> {
    let deadline = tokio::time::Instant::now() + FOLLOW;
    let mut executor = None;
    loop {
        if executor.is_none() {
            // The route can change while a run lasts, such as when the agent restarts.
            let server = Server::query().find_or_fail(server.id).await?;
            executor = package_control::executor(&server).await.ok();
        }
        let state = match &executor {
            Some(executor) => unit_state(executor, &run).await.ok(),
            None => None,
        };
        match (state, &executor) {
            (Some(UnitState::Running), Some(executor)) => drain(executor, &mut run, false).await?,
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
                if run.created_at < agent::seconds_ago(GIVE_UP_SECONDS) {
                    let message = "The panel lost contact with the host. The operation may still be running there.";
                    return finish(&mut run, PackageRunStatus::Failed, None, message).await;
                }
            }
        }

        server_leases::claim(run.server_id, &lease_owner(run.id), LEASE_SECONDS).await?;
        update!(ServerPackageRun::query().filter(ServerPackageRun::id.eq(run.id)) {
            updated_at: laravel::now(),
        })
        .await?;
        if tokio::time::Instant::now() >= deadline {
            RunPackageOperation { run_id: run.id }.dispatch().await?;
            return Ok(());
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn clean_up(executor: &CommandExecutor, run: &ServerPackageRun) {
    let os = OsCli::new(executor);
    let _ = os.service(service_name(run)).stop().run().await;
    // Only a failed unit is still loaded here; for any other this has nothing to do.
    let _ = os.service(service_name(run)).reset_failed().run().await;
    let _ = os.file(host_log(run)).delete().run().await;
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
    server_leases::release(run.server_id, &lease_owner(run.id)).await?;
    cache::forget(&updates_cache_key(run.server_id)).await?;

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
