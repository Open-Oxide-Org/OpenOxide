//! The reverse proxy's route files and its container.

use os::OsCli;
use os::docker::DockerCli;
use os::docker::core::{Mount, Port};
use os::docker::handles::RestartPolicy;
use os::exec::{ExecError, ExecResult};
use os::file::FileMode;

use super::{Secret, ensure_dir};
use crate::emit;

pub(super) struct Proxy {
    pub name: String,
    pub image: String,
    pub network: String,
    pub ports: Vec<Port>,
    pub mounts: Vec<Mount>,
    pub restart: RestartPolicy,
    pub extra_network: Option<String>,
}

/// The previous version is kept as `<file>.bak`, and the new one is renamed over the target so that
/// the proxy never reads a partial file.
pub(super) async fn write(cli: &OsCli<'_>, dir: &str, file: &str, config: Option<&Secret>) -> Result<(), String> {
    if file.is_empty() || file.starts_with('.') || file.contains('/') {
        return Err(format!("{file:?} is not a route file name."));
    }
    let path = format!("{dir}/{file}");
    let exists = present(cli.file_api().file(path.as_str()).exists().run().await)
        .map_err(|error| format!("Could not inspect {path}: {error}"))?;
    let Some(config) = config else {
        if exists {
            let delete = cli.file_api().file(path.as_str()).delete();
            delete.run().await.map_err(|e| format!("remove {path} failed: {e}"))?;
        }
        return Ok(());
    };
    ensure_dir(cli, dir).await?;
    if exists {
        let current = cli.file_api().file(path.as_str()).read().execute().await;
        if current.is_ok_and(|out| out.status.success() && out.stdout == config.expose()) {
            return Ok(());
        }
        let backup = cli.file(path.as_str()).copy(format!("{path}.bak"));
        let copied = backup.force(false).preserve(true).execute().await;
        copied.map_err(|e| format!("backing up {path} failed: {e}"))?;
    }
    cli.file_api()
        .file(path.as_str())
        .write_stdin()
        .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
        .atomic()
        .execute(config.expose())
        .await
        .map_err(|e| format!("write {path} failed: {e}"))
}

fn present<T>(test: ExecResult<T>) -> ExecResult<bool> {
    match test {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) async fn replace(docker: &DockerCli, proxy: Proxy) -> Result<(), String> {
    emit::step(format!("Replacing the {} container", proxy.name));
    // A missing container is the normal first-run case.
    match docker.container(&proxy.name).remove().force().run().await {
        Err(error) if !matches!(error, ExecError::CommandFailed { .. }) => return Err(error.to_string()),
        _ => {}
    }
    let containers = docker.containers();
    let mut run = containers
        .create(&proxy.image)
        .detach()
        .name(&proxy.name)
        .restart(proxy.restart)
        .network(&proxy.network);
    for port in proxy.ports {
        run = run.publish(port);
    }
    for mount in proxy.mounts {
        run = run.mount(mount);
    }
    run.run().await.map_err(|error| error.to_string())?;
    if let Some(network) = &proxy.extra_network {
        let networks = docker.networks();
        let connect = networks.connect(network, &proxy.name);
        connect.run().await.map_err(|error| error.to_string())?;
    }
    Ok(())
}
