//! Keeps what a compose project was running, so a release that does not come up can be replaced by it.

use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;

use super::compose_health::{ComposeState, compose_state};
use super::execute::{compose_up, ensure_dir, read_remote_file, write_remote_file};
use super::plan::{ComposePlan, ComposeSource};
use crate::jobs::deploy_log::DeployLog;
use crate::services::server_executor::ServerExecutor;

const POLL: Duration = Duration::from_secs(2);
const ATTEMPTS: u32 = 90;
/// Consecutive good polls before the project counts as up.
const STABLE_POLLS: u32 = 3;

pub(super) async fn wait_until_up(
    docker: &DockerCli,
    compose: &ComposePlan,
    log: &mut DeployLog,
) -> Result<(), String> {
    log.step("Checking that the containers stay up").await;
    let mut stable = 0;
    let mut waiting_on = String::new();
    for _ in 0..ATTEMPTS {
        let containers = docker
            .compose()
            .ps()
            .project(&compose.project)
            .file(&compose.file)
            .env_file(&compose.env_path)
            .all()
            .list()
            .await;
        match containers {
            // A custom command may start nothing at all.
            Ok(containers) if containers.is_empty() => return Ok(()),
            Ok(containers) => match compose_state(&containers) {
                ComposeState::Up => stable += 1,
                ComposeState::Starting => stable = 0,
                ComposeState::Failed(reason) => return Err(format!("Health check failed: {reason}")),
            },
            Err(error) => {
                stable = 0;
                waiting_on = format!(" docker compose ps failed: {error}");
            }
        }
        if stable >= STABLE_POLLS {
            return Ok(());
        }
        tokio::time::sleep(POLL).await;
    }
    Err(format!("The containers did not become healthy in time.{waiting_on}"))
}

enum Source {
    Yaml(String),
    Commit(String),
}

/// The files and source of the project that was up before this deployment.
pub(super) struct Snapshot {
    env: String,
    adjacent_env: Option<(String, String)>,
    files: Vec<(String, String)>,
    source: Source,
}

/// `None` when nothing healthy is running or what it runs cannot be read back. Stacks are left to
/// Swarm's own rollback.
pub(super) async fn snapshot(
    cli: &OsCli<'_>,
    docker: &DockerCli,
    server: &ServerExecutor,
    compose: &ComposePlan,
) -> Option<Snapshot> {
    if compose.stack {
        return None;
    }
    let running = docker
        .compose()
        .ps()
        .project(&compose.project)
        .all()
        .list()
        .await
        .ok()?;
    if running.is_empty() || compose_state(&running) != ComposeState::Up {
        return None;
    }
    let env = read_remote_file(server, cli, &compose.dir, &compose.env_path).await?;
    let source = match &compose.source {
        ComposeSource::Raw { .. } => Source::Yaml(read_remote_file(server, cli, &compose.dir, &compose.file).await?),
        ComposeSource::Git { checkout, .. } => Source::Commit(super::execute::head_commit(cli, checkout).await?),
    };
    let adjacent_env = match compose.file.rsplit_once('/') {
        Some((dir, _)) if dir != compose.dir => {
            let path = format!("{dir}/.env");
            read_remote_file(server, cli, dir, &path)
                .await
                .map(|content| (path, content))
        }
        _ => None,
    };
    let mut files = Vec::new();
    for (name, _) in &compose.files {
        let path = format!("{}/files/{name}", compose.dir);
        if let Some(content) = read_remote_file(server, cli, &compose.dir, &path).await {
            files.push((path, content));
        }
    }

    Some(Snapshot {
        env,
        adjacent_env,
        files,
        source,
    })
}

impl Snapshot {
    pub(super) async fn write_back(&self, cli: &OsCli<'_>, compose: &ComposePlan) -> Result<(), String> {
        ensure_dir(cli, &compose.dir).await?;
        write_remote_file(cli, &compose.env_path, &self.env).await?;
        match (&self.source, &compose.source) {
            (Source::Yaml(yaml), _) => write_remote_file(cli, &compose.file, yaml).await?,
            (Source::Commit(commit), ComposeSource::Git { checkout, branch, .. }) => {
                Clone::clone(&cli.git())
                    .with_repository(checkout.as_str())
                    .checkout()
                    .force()
                    .create_or_reset(branch)
                    .start_point(commit)
                    .run()
                    .await
                    .map_err(|e| format!("git checkout failed: {e}"))?;
            }
            (Source::Commit(_), ComposeSource::Raw { .. }) => {}
        }
        for (path, content) in self.adjacent_env.iter().chain(&self.files) {
            write_remote_file(cli, path, content).await?;
        }
        Ok(())
    }
}

/// Brings the previous version back after `error`, and returns the message the deployment fails with.
pub(super) async fn restore(
    previous: Option<Snapshot>,
    cli: &OsCli<'_>,
    docker: &DockerCli,
    compose: &ComposePlan,
    error: String,
    log: &mut DeployLog,
) -> String {
    let Some(previous) = previous else {
        return format!("{error}\nThere was no healthy previous version to restore.");
    };
    log.step("Restoring the previous compose version").await;
    let restored = async {
        previous.write_back(cli, compose).await?;
        // Pulling again could bring back the very image that just failed.
        compose_up(docker, compose, false, log).await
    }
    .await;
    match restored {
        Ok(()) => format!("{error}\nThe deployment failed; the previous version was restored."),
        Err(restore) => format!("{error}\nRestoring the previous version also failed: {restore}"),
    }
}
