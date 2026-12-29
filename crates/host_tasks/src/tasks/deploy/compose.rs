//! Compose projects and the stacks made from them.

use crate::services::deploy::checkout::SeenBlobs;
use crate::services::deploy::common::write_file;
use crate::services::deploy::compose::{build_images, has_stack, is_stale_network_error, preflight, remove_stack};
use crate::services::deploy::release::{ComposeRelease, ComposeRevert};
use crate::services::deploy::{release, stack_deploy, up};
use crate::tasks::deploy::common::Secret;
use agent_proto_macros::host_service;
use std::time::Duration;

use os::exec::ExecError;

use crate::prelude::*;

#[host_service]
impl Deploy {
    /// `docker compose up` for a project already written to this machine, or the user's own compose
    /// command, then waits for its containers to stay up.
    #[task(ComposeUp)]
    async fn compose_up(
        files: ComposeFiles,
        custom: Vec<String>,
        build: bool,
        pull: bool,
        ready_cap_secs: u32,
    ) -> Result<(), String> {
        let cap = Duration::from_secs(ready_cap_secs.into());
        up::up(&ctx::docker(), &files, &custom, build, pull, cap).await
    }

    #[task(ComposeDown)]
    async fn compose_down(files: ComposeFiles) -> Result<(), String> {
        ctx::docker()
            .compose()
            .down()
            .project(&files.project)
            .file(&files.file)
            .env_file(&files.env_path)
            .remove_orphans()
            .run()
            .await
            .map(drop)
            .map_err(|e| format!("docker compose down failed: {e}"))
    }

    #[task(RecreateCompose)]
    async fn recreate_compose(files: ComposeFiles, limit_secs: u32) -> Result<(), String> {
        let docker = ctx::docker();
        let limit = Duration::from_secs(limit_secs.into());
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
            .unwrap_or_else(|_| Err(format!("docker compose up did not finish within {}s", limit_secs)))
    }

    #[task(PrepareCompose)]
    async fn prepare_compose(release: ComposeRelease) -> Result<SeenBlobs, String> {
        release::prepare(&ctx::os().cli(), &release).await
    }

    #[task(RevertCompose)]
    async fn revert_compose(revert: ComposeRevert) -> Result<(), String> {
        release::write_back(&ctx::os().cli(), &revert).await
    }

    #[task(WriteComposeOverride)]
    async fn write_compose_override(path: String, content: Secret) -> Result<(), String> {
        write_file(&ctx::os().cli(), &path, content.expose()).await
    }

    #[task(RemovePreviousStack)]
    async fn remove_previous_stack(stack: String) -> Result<(), String> {
        let docker = ctx::docker();
        let stack = &stack;
        if !has_stack(&docker, stack).await? {
            return Ok(());
        }
        emit::step(format!("Removing the Swarm stack {stack}"));
        remove_stack(&docker, stack).await
    }

    /// The variables are only ever passed to the process.
    #[task(DeployStack)]
    async fn deploy_stack(
        project: String,
        file: String,
        overrides: Vec<String>,
        flags: Vec<String>,
        env: Vec<(String, Secret)>,
    ) -> Result<(), String> {
        stack_deploy::deploy(&ctx::docker(), &project, &file, &overrides, &flags, &env).await
    }

    #[task(PreflightStack)]
    async fn preflight_stack(control: ControlServer, target: Option<StackTarget>) -> Result<(), String> {
        preflight(&ctx::docker(), &control, target.as_ref()).await
    }

    #[task(BuildStackImages)]
    async fn build_stack_images(build: StackImages) -> Result<(), String> {
        build_images(&ctx::docker(), &build).await
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComposeFiles {
    pub project: String,
    pub file: String,
    pub env_path: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ComposeState {
    Up,
    Starting,
    /// Every container exited cleanly, so nothing is running.
    Finished,
    Failed(String),
}

pub const SWARM_POLL_MS: u64 = 1_000;

pub const SWARM_DEFAULT_MONITOR_NS: u64 = 30_000_000_000;

pub const SWARM_MIN_UPDATE_TIMEOUT_MS: u64 = 10 * 60 * 1_000;

pub const SWARM_UPDATE_TIMEOUT_BUFFER_MS: u64 = 60 * 1_000;

/// How a rolling update or rollback is paced, as Swarm stores it.
#[derive(Clone, Copy, Debug, Default)]
pub struct RolloutPhase {
    /// 0 = all at once.
    pub parallelism: Option<u64>,
    pub delay_ns: Option<u64>,
    pub monitor_ns: Option<u64>,
}

/// The server running the cluster commands, as the panel knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlServer {
    pub name: String,
    /// Whether the panel has it in a cluster already.
    pub recorded: bool,
}

/// The node a stack's unconstrained services are placed on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StackTarget {
    pub name: String,
    pub node_id: String,
}

/// The images `docker stack deploy` cannot build itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StackImages {
    pub files: ComposeFiles,
    /// Written beside the compose file, naming the image of each built service.
    pub override_file: String,
    pub override_yaml: Secret,
    /// The services built, each with the image it becomes.
    pub images: Vec<(String, String)>,
    pub pull: bool,
    /// Without a registry only this node gets the images.
    pub push: bool,
    pub single_node_only: bool,
}
