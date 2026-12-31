//! A compose release run on its machine, from the snapshot of what was up to its routes.

use std::time::Duration;

use os::docker::DockerCli;

use crate::prelude::*;
use crate::services::deploy::checkout::{Checkout, RepositoryKey, head_commit};
use crate::services::deploy::compose::{compose_state, has_stack, remove_stack};
use crate::services::deploy::registry::docker_login;
use crate::services::deploy::release::{
    ComposeInput, ComposeRelease, ComposeRevert, RestoreInput, prepare, write_back,
};
use crate::services::deploy::routes::publish_routes;
use crate::services::deploy::up::up;
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::compose::{ComposeFiles, ComposeState};
use crate::tasks::deploy::compose_application::{
    ComposePrevious, ComposeSnapshot, ComposeStage, DeployComposeReport, PreviousPatches, SnapshotSource,
};
use crate::tasks::deploy::registry::RegistrySignIn;
use crate::tasks::deploy::routes::RoutePlan;

/// The most of one file kept to be written back.
const SNAPSHOT_BYTES: u64 = 256 * 1024;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn deploy_compose(
    registry: Option<RegistrySignIn>,
    release: ComposeRelease,
    project: String,
    previous_patches: PreviousPatches,
    custom: Vec<String>,
    pull: bool,
    ready_cap_secs: u32,
    routes: Option<RoutePlan>,
) -> Result<DeployComposeReport, String> {
    let os = ctx::os();
    let cli = os.cli();
    let docker = cli.docker();
    let cap = Duration::from_secs(ready_cap_secs.into());
    let files = ComposeFiles {
        project,
        file: release.file.clone(),
        env_path: release.env_path.clone(),
    };
    let phases = 3 + u32::from(routes.is_some());

    if let Some(registry) = &registry {
        emit::step(format!("Signing in to registry {}", registry.host));
        docker_login(&docker, &registry.host, &registry.username, registry.password.expose()).await?;
    }
    // Read before anything is overwritten.
    let previous = match snapshot(&cli, &docker, &release, &files).await {
        Ok(previous) => previous,
        Err(error) => {
            emit::step(format!("Warning: {error} This deployment cannot be rolled back."));
            ComposePrevious::Unknown
        }
    };
    emit::compose(ComposeStage::Previous {
        previous: previous.clone(),
    })
    .await;
    emit::progress(1, phases);

    let build = matches!(release.input, ComposeInput::Git { .. });
    let seen = match prepare(&cli, &release).await {
        Ok(seen) => seen,
        Err(error) => {
            if let ComposePrevious::Healthy { snapshot } = &previous {
                write_back(&cli, &revert(&release, snapshot, previous_patches)).await?;
            }
            emit::compose(ComposeStage::Settled).await;
            remove_keys(&cli, &release).await;
            return Err(error);
        }
    };
    emit::progress(2, phases);

    emit::compose(ComposeStage::Starting).await;
    let replaced = async {
        if has_stack(&docker, &files.project).await? {
            emit::step(format!("Removing the Swarm stack {}", files.project));
            remove_stack(&docker, &files.project).await?;
        }
        Ok::<(), String>(())
    }
    .await;
    if let Err(error) = replaced {
        emit::compose(ComposeStage::Settled).await;
        remove_keys(&cli, &release).await;
        return Err(error);
    }
    if let Err(error) = up(&docker, &files, &custom, build, pull, cap).await {
        let message = match &previous {
            ComposePrevious::Healthy { snapshot } => {
                emit::step("Restoring the previous compose version");
                let restored = async {
                    write_back(&cli, &revert(&release, snapshot, previous_patches)).await?;
                    // Pulling again could bring back the very image that just failed.
                    up(&docker, &files, &custom, build, false, cap).await
                }
                .await;
                match restored {
                    Ok(()) => format!("{error}\nThe deployment failed; the previous version was restored."),
                    Err(restore) => format!("{error}\nRestoring the previous version also failed: {restore}"),
                }
            }
            _ => format!("{error}\nThere was no healthy previous version to restore."),
        };
        emit::compose(ComposeStage::Settled).await;
        remove_keys(&cli, &release).await;
        return Err(message);
    }
    emit::compose(ComposeStage::Settled).await;
    emit::progress(3, phases);

    let commit_sha = match &release.input {
        ComposeInput::Git { checkout } => head_commit(&cli, &checkout.dir).await,
        ComposeInput::Raw { .. } => None,
    };
    remove_keys(&cli, &release).await;
    // The release is serving by now, so a routing failure is reported and not returned.
    let routes = match routes {
        Some(plan) => {
            let published = publish_routes(plan).await;
            emit::progress(4, phases);
            Some(published)
        }
        None => None,
    };
    Ok(DeployComposeReport {
        seen,
        commit_sha,
        routes,
    })
}

/// What was up before. A file too large to copy whole is an error: writing part of it back would
/// break what was running.
async fn snapshot(
    cli: &OsCli<'_>,
    docker: &DockerCli,
    release: &ComposeRelease,
    files: &ComposeFiles,
) -> Result<ComposePrevious, String> {
    let running = docker.compose().ps().project(&files.project).all().list().await;
    let Ok(running) = running else {
        return Ok(ComposePrevious::Unknown);
    };
    if running.is_empty() {
        return Ok(ComposePrevious::Nothing);
    }
    if compose_state(&running) != ComposeState::Up {
        return Ok(ComposePrevious::Unknown);
    }
    let Some(env) = read(cli, &release.env_path).await? else {
        return Ok(ComposePrevious::Unknown);
    };
    let source = match &release.input {
        ComposeInput::Raw { .. } => read(cli, &release.file).await?.map(|yaml| SnapshotSource::Yaml {
            yaml: Secret::new(yaml),
        }),
        ComposeInput::Git { checkout } => head_commit(cli, &checkout.dir)
            .await
            .map(|commit| SnapshotSource::Commit { commit }),
    };
    let Some(source) = source else {
        return Ok(ComposePrevious::Unknown);
    };
    let mut paths = Vec::new();
    if let Some((dir, _)) = release.file.rsplit_once('/')
        && dir != release.dir
    {
        paths.push(format!("{dir}/.env"));
    }
    paths.extend(
        release
            .configs
            .iter()
            .map(|(name, _)| format!("{}/files/{name}", release.dir)),
    );
    let mut kept = Vec::new();
    for path in paths {
        if let Some(content) = read(cli, &path).await? {
            kept.push((path, Secret::new(content)));
        }
    }
    Ok(ComposePrevious::Healthy {
        snapshot: ComposeSnapshot {
            env: Secret::new(env),
            files: kept,
            source,
        },
    })
}

/// `None` when the file is missing or unreadable.
async fn read(cli: &OsCli<'_>, path: &str) -> Result<Option<String>, String> {
    let read = cli.file_api().file(path).read().max_bytes(SNAPSHOT_BYTES + 1);
    let content = read
        .execute()
        .await
        .ok()
        .filter(|out| out.status.success())
        .map(|out| out.stdout);
    if content
        .as_ref()
        .is_some_and(|content| content.len() as u64 > SNAPSHOT_BYTES)
    {
        return Err(format!("{path} is larger than {} KiB.", SNAPSHOT_BYTES / 1024));
    }
    Ok(content)
}

fn revert(release: &ComposeRelease, snapshot: &ComposeSnapshot, patches: PreviousPatches) -> ComposeRevert {
    let input = match (&snapshot.source, &release.input) {
        (SnapshotSource::Yaml { yaml }, _) => RestoreInput::Yaml { yaml: yaml.clone() },
        (SnapshotSource::Commit { commit }, ComposeInput::Git { checkout }) => {
            let Checkout {
                dir,
                branch,
                submodules,
                auth,
                ..
            } = checkout;
            RestoreInput::Commit {
                checkout: dir.clone(),
                branch: branch.clone(),
                commit: commit.clone(),
                submodules: *submodules,
                auth: auth.clone().filter(|_| *submodules),
                clear: patches.clear,
                reapply: patches.reapply,
            }
        }
        (SnapshotSource::Commit { .. }, ComposeInput::Raw { .. }) => RestoreInput::Untouched,
    };
    ComposeRevert {
        dir: release.dir.clone(),
        env_path: release.env_path.clone(),
        env: snapshot.env.clone(),
        file: release.file.clone(),
        input,
        files: snapshot.files.clone(),
    }
}

/// The checkout's deploy key, which nothing else on this machine needs once it is fetched.
async fn remove_keys(cli: &OsCli<'_>, release: &ComposeRelease) {
    let ComposeInput::Git { checkout } = &release.input else {
        return;
    };
    let Some(RepositoryKey::SshKey { path, .. }) = &checkout.auth else {
        return;
    };
    if let Err(error) = cli.file_api().file(path.as_str()).delete().run().await {
        emit::step(format!(
            "Warning: the deploy key {path} was left on the server: {error}"
        ));
    }
}
