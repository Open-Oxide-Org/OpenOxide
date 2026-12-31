//! Keeps what a compose project was running, so a release that does not come up can be replaced by it.

use std::sync::Arc;

use host_tasks::{
    ComposeDown, ComposePrevious, ComposeRevert, ComposeStage, ComposeState, RestoreInput, RevertCompose, Secret,
    SnapshotSource, compose_state,
};
use os::OsCli;
use os::docker::DockerCli;
use os::exec::CommandExecutor;

use super::execute::{compose_files, compose_up, read_remote_file, repository_key};
use super::patches::PlannedPatch;
use super::plan::{ComposePlan, ComposeSource};
use super::rollout::{Swap, bounded};
use super::rollout_task;
use super::source::RepositoryAuth;
use crate::jobs::deploy_log::DeployLog;
use crate::services::server::executor::ServerExecutor;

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

/// Records how far a one-task release got, so that one cut off is undone like any other.
pub(super) fn track(swap: &Swap, stage: ComposeStage) {
    let undo = match stage {
        ComposeStage::Previous { previous } => Some(ComposeUndo {
            previous: Arc::new(previous.into()),
            started: false,
        }),
        ComposeStage::Starting => swap.compose().map(|undo| ComposeUndo {
            previous: undo.previous.clone(),
            started: true,
        }),
        ComposeStage::Settled => None,
    };
    swap.set_compose(undo);
}

impl From<ComposePrevious> for Previous {
    fn from(previous: ComposePrevious) -> Self {
        let snapshot = match previous {
            ComposePrevious::Healthy { snapshot } => snapshot,
            ComposePrevious::Nothing => return Self::Nothing,
            ComposePrevious::Unknown => return Self::Unknown,
        };
        Self::Healthy(Snapshot {
            env: snapshot.env.expose().to_string(),
            // Among the files already.
            adjacent_env: None,
            files: snapshot
                .files
                .into_iter()
                .map(|(path, content)| (path, content.expose().to_string()))
                .collect(),
            source: match snapshot.source {
                SnapshotSource::Yaml { yaml } => Source::Yaml(yaml.expose().to_string()),
                SnapshotSource::Commit { commit } => Source::Commit(commit),
            },
        })
    }
}

/// What putting a checkout back needs.
pub(crate) struct Access<'a> {
    /// Where a compose task is handed over.
    pub link: &'a ServerExecutor,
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
        ComposeSource::Git { checkout, .. } => host_tasks::head_commit(cli, checkout).await.map(Source::Commit),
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
        compose: &ComposePlan,
        access: &Access<'_>,
        log: &mut DeployLog,
    ) -> Result<(), String> {
        let input = match (&self.source, &compose.source) {
            (Source::Yaml(yaml), _) => RestoreInput::Yaml {
                yaml: Secret::new(yaml),
            },
            (
                Source::Commit(commit),
                ComposeSource::Git {
                    checkout,
                    branch,
                    submodules,
                    ..
                },
            ) => RestoreInput::Commit {
                checkout: checkout.clone(),
                branch: branch.clone(),
                commit: commit.clone(),
                submodules: *submodules,
                auth: submodules
                    .then(|| repository_key(access.executor, access.auth, access.swap))
                    .flatten(),
                clear: compose
                    .patches
                    .owned()
                    .iter()
                    .map(|path| path.as_str().to_string())
                    .collect(),
                reapply: compose.previous_patches.iter().map(PlannedPatch::to_file).collect(),
            },
            (Source::Commit(_), ComposeSource::Raw { .. }) => RestoreInput::Untouched,
        };
        let task = RevertCompose {
            revert: ComposeRevert {
                dir: compose.dir.clone(),
                env_path: compose.env_path.clone(),
                env: Secret::new(&self.env),
                file: compose.file.clone(),
                input,
                files: self
                    .adjacent_env
                    .iter()
                    .chain(&self.files)
                    .map(|(path, content)| (path.clone(), Secret::new(content)))
                    .collect(),
            },
        };
        rollout_task::step(access.link, access.executor, task, access.swap, log).await
    }
}

/// Brings the previous version back after `error`, and returns the message the deployment fails with.
pub(super) async fn restore(
    previous: &Previous,
    compose: &ComposePlan,
    access: &Access<'_>,
    error: String,
    log: &mut DeployLog,
) -> String {
    // Nothing may be put back under a task that is still changing it.
    if let Err(stop) = access.swap.stop_host_task().await {
        return format!("{error}\nThe previous version was not restored, as the task on the host did not stop: {stop}");
    }
    let Previous::Healthy(previous) = previous else {
        return format!("{error}\nThere was no healthy previous version to restore.");
    };
    log.step("Restoring the previous compose version").await;
    let restored = async {
        previous.write_back(compose, access, log).await?;
        // Pulling again could bring back the very image that just failed.
        compose_up(access, compose, false, log).await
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
    access.swap.stop_host_task().await?;
    let Some(undo) = access.swap.compose() else {
        return Ok(None);
    };
    bounded(async {
        match (&*undo.previous, undo.started) {
            (Previous::Healthy(previous), false) => {
                previous.write_back(compose, access, log).await?;
                Ok(Some(
                    "Restored the previous compose files; the containers were not touched",
                ))
            }
            (Previous::Healthy(previous), true) => {
                previous.write_back(compose, access, log).await?;
                compose_up(access, compose, false, log).await?;
                Ok(Some("Restored the previous compose version"))
            }
            (Previous::Nothing, true) => {
                let down = ComposeDown {
                    files: compose_files(compose),
                };
                rollout_task::step(access.link, access.executor, down, access.swap, log).await?;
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
