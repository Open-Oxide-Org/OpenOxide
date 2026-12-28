//! Keeps what a compose project was running, so a release that does not come up can be replaced by it.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::exec::CommandExecutor;

use super::compose_health::{ComposeState, compose_state};
use super::execute::{compose_up, ensure_dir, git_auth, read_remote_file, write_env_file, write_remote_file};
use super::health_wait::{HEALTHCHECK_FORMAT, ready_limit};
use super::patches;
use super::plan::{ComposePlan, ComposeSource};
use super::rollout::{Swap, bounded, checkout_commit};
use super::source::RepositoryAuth;
use crate::jobs::deploy_log::DeployLog;
use crate::services::server::executor::ServerExecutor;

const POLL: Duration = Duration::from_secs(2);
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
    let mut limit = ready_limit("");
    let mut measured = BTreeSet::new();
    let mut attempt = 0;
    loop {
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
            Ok(containers) => {
                let state = compose_state(&containers);
                match state {
                    ComposeState::Up | ComposeState::Finished => stable += 1,
                    ComposeState::Starting => stable = 0,
                    ComposeState::Failed(reason) => return Err(format!("Health check failed: {reason}")),
                }
                if stable >= STABLE_POLLS {
                    if state == ComposeState::Finished {
                        log.step("Every container has exited successfully; nothing is left running")
                            .await;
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
                        limit = limit.max(ready_limit(out.stdout.trim()));
                    }
                }
            }
            Err(error) => {
                stable = 0;
                waiting_on = format!(" docker compose ps failed: {error}");
            }
        }
        attempt += 1;
        if attempt * POLL.as_secs() >= limit.as_secs() {
            return Err(format!("The containers did not become healthy in time.{waiting_on}"));
        }
        tokio::time::sleep(POLL).await;
    }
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

/// What a compose project was doing before this deployment touched it.
pub(super) enum Previous {
    Healthy(Snapshot),
    /// No container existed, so whatever this deployment starts may be removed again.
    Nothing,
    /// Something was there that cannot be put back; it is left as it is.
    Unknown,
}

/// A compose deployment in progress, kept so a cancelled or timed out one can be undone.
pub(super) struct ComposeUndo {
    pub previous: Arc<Previous>,
    /// Whether containers may have been changed, and not only files.
    pub started: bool,
}

/// What putting a checkout back needs.
pub(crate) struct Access<'a> {
    pub executor: &'a CommandExecutor,
    pub auth: Option<&'a RepositoryAuth>,
    pub swap: &'a Swap,
}

/// Stacks are left to Swarm's own rollback. A file too large to copy whole is an error: writing part of it back would
/// break what was running.
pub(super) async fn snapshot(
    cli: &OsCli<'_>,
    docker: &DockerCli,
    server: &ServerExecutor,
    compose: &ComposePlan,
) -> Result<Previous, String> {
    if compose.stack {
        return Ok(Previous::Unknown);
    }
    let running = docker.compose().ps().project(&compose.project).all().list().await;
    let Ok(running) = running else {
        return Ok(Previous::Unknown);
    };
    if running.is_empty() {
        return Ok(Previous::Nothing);
    }
    if compose_state(&running) != ComposeState::Up {
        return Ok(Previous::Unknown);
    }
    let Some(env) = read_remote_file(server, cli, &compose.dir, &compose.env_path).await? else {
        return Ok(Previous::Unknown);
    };
    let source = match &compose.source {
        ComposeSource::Raw { .. } => read_remote_file(server, cli, &compose.dir, &compose.file)
            .await?
            .map(Source::Yaml),
        ComposeSource::Git { checkout, .. } => super::execute::head_commit(cli, checkout).await.map(Source::Commit),
    };
    let Some(source) = source else {
        return Ok(Previous::Unknown);
    };
    let adjacent_env = match compose.file.rsplit_once('/') {
        Some((dir, _)) if dir != compose.dir => {
            let path = format!("{dir}/.env");
            read_remote_file(server, cli, dir, &path)
                .await?
                .map(|content| (path, content))
        }
        _ => None,
    };
    let mut files = Vec::new();
    for (name, _) in &compose.files {
        let path = format!("{}/files/{name}", compose.dir);
        if let Some(content) = read_remote_file(server, cli, &compose.dir, &path).await? {
            files.push((path, content));
        }
    }

    Ok(Previous::Healthy(Snapshot {
        env,
        adjacent_env,
        files,
        source,
    }))
}

impl Snapshot {
    pub(super) async fn write_back(
        &self,
        cli: &OsCli<'_>,
        compose: &ComposePlan,
        access: &Access<'_>,
        log: &mut DeployLog,
    ) -> Result<(), String> {
        ensure_dir(cli, &compose.dir).await?;
        write_env_file(cli, &compose.env_path, &self.env).await?;
        match (&self.source, &compose.source) {
            (Source::Yaml(yaml), _) => write_remote_file(cli, &compose.file, yaml).await?,
            (
                Source::Commit(commit),
                ComposeSource::Git {
                    checkout,
                    branch,
                    submodules,
                    ..
                },
            ) => {
                let auth = match submodules {
                    true => git_auth(cli, access.executor, access.auth, access.swap).await?,
                    false => None,
                };
                patches::clear(cli, checkout, &compose.patches.owned(), log).await?;
                checkout_commit(cli, checkout, branch, commit, *submodules, auth.as_ref(), log).await?;
                patches::reapply(cli, checkout, &compose.previous_patches, log).await?;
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
    previous: &Previous,
    cli: &OsCli<'_>,
    docker: &DockerCli,
    compose: &ComposePlan,
    access: &Access<'_>,
    error: String,
    log: &mut DeployLog,
) -> String {
    let Previous::Healthy(previous) = previous else {
        return format!("{error}\nThere was no healthy previous version to restore.");
    };
    log.step("Restoring the previous compose version").await;
    let restored = async {
        previous.write_back(cli, compose, access, log).await?;
        // Pulling again could bring back the very image that just failed.
        compose_up(docker, compose, false, log).await
    }
    .await;
    match restored {
        Ok(()) => format!("{error}\nThe deployment failed; the previous version was restored."),
        Err(restore) => format!("{error}\nRestoring the previous version also failed: {restore}"),
    }
}

/// Undoes a compose deployment that was cancelled or ran out of time, and says what it did.
pub(crate) async fn abandon_compose(
    compose: &ComposePlan,
    access: &Access<'_>,
    log: &mut DeployLog,
) -> Result<Option<&'static str>, String> {
    let Some(undo) = access.swap.compose() else {
        return Ok(None);
    };
    let cli = OsCli::new(access.executor);
    let docker = cli.docker();
    bounded(async {
        match (&*undo.previous, undo.started) {
            (Previous::Healthy(previous), false) => {
                previous.write_back(&cli, compose, access, log).await?;
                Ok(Some(
                    "Restored the previous compose files; the containers were not touched",
                ))
            }
            (Previous::Healthy(previous), true) => {
                previous.write_back(&cli, compose, access, log).await?;
                compose_up(&docker, compose, false, log).await?;
                Ok(Some("Restored the previous compose version"))
            }
            (Previous::Nothing, true) => {
                docker
                    .compose()
                    .down()
                    .project(&compose.project)
                    .file(&compose.file)
                    .env_file(&compose.env_path)
                    .remove_orphans()
                    .run()
                    .await
                    .map_err(|e| format!("docker compose down failed: {e}"))?;
                Ok(Some("Removed the partly started containers; volumes are kept"))
            }
            (Previous::Unknown, true) => Ok(Some(
                "There was no healthy previous version to restore; check the containers on the server",
            )),
            (Previous::Nothing | Previous::Unknown, false) => Ok(None),
        }
    })
    .await
}
