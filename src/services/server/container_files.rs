//! The file manager inside a running container. The operations are those of [`super::files`];
//! here the container is checked first, so that each way it cannot be browsed says so.

use os::OsCli;
use os::dir::{PinnedDir, PinnedError, PinnedFailure};
use os::docker::DockerCli;
use os::exec::{CommandExecutor, ExecError};

use super::files::FileSystem;

#[derive(Debug, thiserror::Error)]
pub enum ContainerError {
    #[error("The container is not running. Start or redeploy the service to browse its files.")]
    NotRunning,
    #[error("The container is paused. Unpause it to browse its files.")]
    Paused,
    #[error("This container has no shell (a distroless or scratch image), so its files cannot be browsed.")]
    NoShell,
    #[error("This container lacks a tool file browsing needs (stat, readlink, head, sha256sum or mktemp).")]
    MissingTools,
    #[error("{0}")]
    Unreachable(String),
}

#[derive(Debug)]
pub struct ContainerFs {
    executor: CommandExecutor,
    container: String,
}

impl FileSystem for ContainerFs {
    fn pinned<'a>(&'a self, directory: &str) -> PinnedDir<'a> {
        OsCli::new(&self.executor)
            .dir(directory)
            .pinned()
            .in_container(&self.container)
    }
}

impl ContainerFs {
    /// `executor` reaches the server whose Docker runs `container`.
    pub async fn open(executor: CommandExecutor, container: String) -> Result<Self, ContainerError> {
        let docker = DockerCli::from_executor(executor.clone());
        let state = docker.containers().inspect_raw(&container).await.map_err(|error| {
            let message = error.to_string();
            if message.contains("No such") {
                ContainerError::NotRunning
            } else {
                ContainerError::Unreachable(format!("docker inspect failed: {message}"))
            }
        })?;
        let state = &state["State"];
        if state["Paused"] == true {
            return Err(ContainerError::Paused);
        }
        if state["Running"] != true || state["Restarting"] == true {
            return Err(ContainerError::NotRunning);
        }

        let files = Self { executor, container };
        files.pinned("/").probe().await.map_err(probe_error)?;
        Ok(files)
    }
}

/// `docker exec` exits 126 or 127 when the image has no `sh` to start.
fn probe_error(error: PinnedError) -> ContainerError {
    match error {
        PinnedError::Refused(PinnedFailure::Unsupported) => ContainerError::MissingTools,
        PinnedError::Exec(ExecError::CommandFailed {
            code: Some(126 | 127), ..
        }) => ContainerError::NoShell,
        PinnedError::Exec(ExecError::CommandFailed { stderr, .. }) if stderr.contains("is not running") => {
            ContainerError::NotRunning
        }
        other => ContainerError::Unreachable(format!("docker exec failed: {other}")),
    }
}
