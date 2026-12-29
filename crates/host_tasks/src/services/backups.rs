use crate::prelude::*;
use os::docker::DockerCli;
use os::exec::CommandExecutor;
use platform::utils::backup::volume::{VolumeBackup, VolumeServiceTarget, VolumeSource};
use platform::utils::setup::HostTool;

/// Makes sure rclone is there and the volume to copy exists, before anything is stopped for it.
pub(crate) async fn prepare_volume(source: VolumeSource) -> Result<(), String> {
    let executor = ctx::executor();
    let cli = OsCli::new(&executor);
    // The agent host has no shell here; its transport installs rclone when the host lacks it.
    let available = match &executor {
        CommandExecutor::Agent(_) => executor.run("rclone", ["version"]).await.map(|out| out.success()),
        _ => HostTool::Rclone.ensure(&executor).await.map(|()| true),
    };
    if !matches!(available, Ok(true)) {
        return Err(
            "rclone is not available on this server and could not be installed. Run server setup again.".to_string(),
        );
    }
    // Mounting a missing source would create an empty one and report an empty backup as a success.
    let docker: DockerCli = cli.docker();
    match &source {
        VolumeSource::Volume(name) => docker
            .volume(name)
            .inspect_raw()
            .await
            .map(drop)
            .map_err(|e| format!("Docker volume {name} was not found: {e}")),
        VolumeSource::Directory(path) => cli
            .dir_api()
            .dir(path.as_str())
            .exists()
            .run()
            .await
            .map(drop)
            .map_err(|e| format!("Database directory {path} was not found: {e}")),
    }
}

/// The panel stops and starts the containers itself, as it has to remember what it stopped.
pub(crate) fn standalone(source: VolumeSource) -> VolumeBackup {
    VolumeBackup {
        source,
        service: VolumeServiceTarget::Standalone,
        turn_off: false,
    }
}
