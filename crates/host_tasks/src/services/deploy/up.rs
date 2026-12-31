//! `docker compose up`, then waiting for the containers to stay up.

use crate::services::deploy::common::ready_limit;
use crate::services::deploy::compose::{compose_state, is_stale_network_error};
use crate::services::deploy::host_access::host_access;
use crate::tasks::deploy::common::{HEALTHCHECK_FORMAT, STARTUP_LOG_LINES};
use crate::tasks::deploy::compose::{ComposeFiles, ComposeState};
use std::collections::BTreeSet;
use std::time::Duration;

use os::docker::DockerCli;
use tokio_util::sync::CancellationToken;

use crate::prelude::*;
use crate::runtime::stream::follow;

const READY_POLL: Duration = Duration::from_secs(2);

/// Consecutive good polls before a compose project counts as up.
const STABLE_POLLS: u32 = 3;

pub(crate) async fn up(
    docker: &DockerCli,
    files: &ComposeFiles,
    custom: &[String],
    build: bool,
    pull: bool,
    ready_cap: Duration,
) -> Result<(), String> {
    warn_of_host_access(docker, files).await;
    let compose = docker.compose();
    if custom.is_empty() {
        emit::step("Running docker compose up");
        let cancel = CancellationToken::new();
        let up = || {
            let mut up = compose
                .up()
                .project(&files.project)
                .file(&files.file)
                .env_file(&files.env_path)
                .detach()
                .remove_orphans()
                .cancel_with(cancel.clone());
            // Images built from the repository would otherwise be reused from the last commit.
            if build {
                up = up.build();
            }
            if pull {
                up = up.pull_always();
            }
            up
        };
        match follow(|sender| up().stream(sender)).await {
            Err(ExecError::CommandFailed { stderr, .. }) if is_stale_network_error(&stderr) => {
                emit::step("Containers are attached to a deleted network; removing them (volumes are kept)");
                compose
                    .down()
                    .project(&files.project)
                    .file(&files.file)
                    .env_file(&files.env_path)
                    .remove_orphans()
                    .run()
                    .await
                    .map_err(|e| format!("docker compose down failed: {e}"))?;
                emit::step("Running docker compose up again");
                follow(|sender| up().stream(sender))
                    .await
                    .map_err(|e| format!("docker compose up failed: {e}"))?;
            }
            result => result.map_err(|e| format!("docker compose up failed: {e}"))?,
        }
    } else {
        emit::step(format!("Running custom command: docker compose {}", custom.join(" ")));
        let out = compose
            .custom(custom.iter().cloned())
            .project(&files.project)
            .file(&files.file)
            .env_file(&files.env_path)
            .run()
            .await
            .map_err(|e| format!("docker compose command failed: {e}"))?;
        emit::output(&out.stdout);
        emit::output(&out.stderr);
    }

    let up = wait_until_up(docker, files, ready_cap).await;
    report(docker, files).await;
    up?;
    emit::step("Compose stack started");
    Ok(())
}

/// Says in the deployment log what the project can do to the server itself. It only informs, as
/// plenty of legitimate projects need it, so a project that cannot be read is left to `up`.
async fn warn_of_host_access(docker: &DockerCli, files: &ComposeFiles) {
    let config = docker
        .compose()
        .config()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path)
        // The service's variables stay out of the output.
        .no_interpolate()
        .no_env_resolution()
        .run_json()
        .await;
    let Ok(config) = config else { return };
    let directory = files.file.rsplit_once('/').map_or("/", |(directory, _)| directory);
    for finding in host_access(&config, directory) {
        emit::step(format!(
            "Warning: {finding}. Anyone who can change this file can control the server."
        ));
    }
}

/// `docker compose up -d`, forcing the recreation where Compose would reuse the stale containers.
/// Gives up after `limit`.
pub(crate) async fn recreate(docker: &DockerCli, files: &ComposeFiles, limit: Duration) -> Result<(), String> {
    let recreate = async {
        let compose = docker.compose();
        let up = || {
            compose
                .up()
                .project(&files.project)
                .file(&files.file)
                .env_file(&files.env_path)
                .detach()
        };
        let result = match up().run().await {
            Err(ExecError::CommandFailed { stderr, .. }) if is_stale_network_error(&stderr) => {
                up().force_recreate().run().await
            }
            result => result,
        };
        result.map(drop).map_err(|e| e.to_string())
    };
    tokio::time::timeout(limit, recreate)
        .await
        .unwrap_or_else(|_| Err(format!("docker compose up did not finish within {}s", limit.as_secs())))
}

async fn wait_until_up(docker: &DockerCli, files: &ComposeFiles, ready_cap: Duration) -> Result<(), String> {
    emit::step("Checking that the containers stay up");
    let mut stable = 0;
    let mut waiting_on = String::new();
    let mut limit = ready_limit("", ready_cap);
    let mut measured = BTreeSet::new();
    let mut attempt = 0;
    loop {
        let containers = docker
            .compose()
            .ps()
            .project(&files.project)
            .file(&files.file)
            .env_file(&files.env_path)
            .all()
            .list()
            .await;
        match containers {
            // A custom command may start nothing at all.
            Ok(containers) if containers.is_empty() => return Ok(()),
            Ok(containers) => {
                let state = compose_state(&containers);
                match state {
                    ComposeState::Up | ComposeState::Finished => stable += 1,
                    ComposeState::Starting => stable = 0,
                    ComposeState::Failed(reason) => return Err(format!("Health check failed: {reason}")),
                }
                if stable >= STABLE_POLLS {
                    if state == ComposeState::Finished {
                        emit::step("Every container has exited successfully; nothing is left running");
                    }
                    return Ok(());
                }
                for container in containers.iter().filter(|c| c.health == "starting") {
                    if !measured.insert(container.name.clone()) {
                        continue;
                    }
                    let out = docker
                        .containers()
                        .inspect_cmd(&container.name)
                        .format(HEALTHCHECK_FORMAT)
                        .run()
                        .await;
                    if let Ok(out) = out {
                        limit = limit.max(ready_limit(out.stdout.trim(), ready_cap));
                    }
                }
            }
            Err(error) => {
                stable = 0;
                waiting_on = format!(" docker compose ps failed: {error}");
            }
        }
        attempt += 1;
        if attempt * READY_POLL.as_secs() >= limit.as_secs() {
            return Err(format!("The containers did not become healthy in time.{waiting_on}"));
        }
        tokio::time::sleep(READY_POLL).await;
    }
}

async fn report(docker: &DockerCli, files: &ComposeFiles) {
    emit::step("Service status");
    let compose = docker.compose();
    let ps = compose
        .ps()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path);
    match ps.all().run().await {
        Ok(out) => emit::output(&out.stdout),
        Err(error) => emit::log(format!("Could not read service status: {error}")),
    }

    emit::step(format!("Service logs (last {STARTUP_LOG_LINES} lines each)"));
    let logs = compose
        .logs_all()
        .project(&files.project)
        .file(&files.file)
        .env_file(&files.env_path)
        .no_color()
        .tail(STARTUP_LOG_LINES);
    match logs.output().await {
        Ok(out) => {
            emit::output(&out.stdout);
            emit::output(&out.stderr);
        }
        Err(error) => emit::log(format!("Could not read service logs: {error}")),
    }
}
