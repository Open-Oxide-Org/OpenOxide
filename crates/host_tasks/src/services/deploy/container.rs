use crate::prelude::*;
use crate::services::deploy::common::{ensure_dir, ensure_network};
use crate::services::deploy::image::pull;
use crate::services::deploy::postgres::{create_statements_extension, postgres_data_path};
use crate::services::deploy::registry::docker_login;
use crate::services::deploy::rollout::{Limits, roll_out};
use crate::tasks::deploy::container::{ContainerSpec, ImageSource, Readiness};
use crate::tasks::deploy::registry::RegistrySignIn;
use crate::{DeployError, retry};
use os::docker::DockerCli;
use os::docker::error::is_already_exists;
use os::file::FileMode;
use std::time::Duration;

/// Puts `container` in place of the one running, keeping that one unless the new one comes up.
pub(crate) async fn rollout_container(
    container: ContainerSpec,
    source: ImageSource,
    registry: Option<RegistrySignIn>,
    proxy_network: String,
    ready_cap_secs: u32,
    restore_secs: u32,
) -> Result<(), String> {
    let executor = ctx::executor();
    let cli = OsCli::new(&executor);
    let docker = cli.docker();
    let limits = Limits {
        ready: Duration::from_secs(ready_cap_secs.into()),
        restore: Duration::from_secs(restore_secs.into()),
    };
    if let Some(registry) = &registry {
        emit::step(format!("Signing in to registry {}", registry.host));
        docker_login(&docker, &registry.host, &registry.username, registry.password.expose()).await?;
    }

    match &source {
        ImageSource::Built => {}
        ImageSource::Pulled => {}
        ImageSource::Kept => {
            emit::step(format!("Rolling back to image {}", container.image));
            retry::transient(|| async { docker.image(&container.image).inspect().await })
                .await
                .map_err(DeployError::ImageGone)?;
        }
        ImageSource::Database { data_dir, .. } => {
            emit::step(format!("Preparing data directory {data_dir}"));
            ensure_dir(&cli, data_dir).await?;
        }
    }
    ensure_network(&docker, &proxy_network).await?;
    // Pulled before the rollout so the old container keeps serving during the download.
    if matches!(source, ImageSource::Pulled | ImageSource::Database { .. }) {
        pull(&docker, &container.image).await?;
    }
    let postgres = matches!(source, ImageSource::Database { postgres: true, .. });
    let mut container = container;
    if postgres {
        let path = postgres_data_path(&docker, &container.image).await?;
        if let Some((_, target)) = &mut container.mount {
            *target = path;
        }
    }
    write_mount_files(&cli, &container).await?;
    roll_out(&docker, &container, limits).await?;
    if postgres {
        emit::step("Enabling query statistics");
        // The database is already serving, so this is only worth a warning.
        if let Err(error) = create_statements_extension(&docker, &container.name, &container.env).await {
            emit::step(format!(
                "Warning: query statistics (pg_stat_statements) were not enabled: {error}"
            ));
        }
    }
    emit::step(ready_summary(&container));
    Ok(())
}

/// Joins a container to `network`, which it may already be on.
pub(crate) async fn connect_network(docker: &DockerCli, network: &str, container: &str) -> Result<(), String> {
    match docker.networks().connect(network, container).run().await {
        Ok(_) => Ok(()),
        Err(error) if is_already_exists(&error) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) async fn write_mount_files(cli: &OsCli<'_>, container: &ContainerSpec) -> Result<(), String> {
    for (path, content) in &container.options.files {
        if let Some((dir, _)) = path.rsplit_once('/') {
            ensure_dir(cli, dir).await?;
        }
        // World-readable, as the container may not run as root.
        cli.file_api()
            .file(path.as_str())
            .write_stdin()
            .mode(FileMode::OwnerReadWriteGroupReadWorldRead)
            .atomic()
            .execute(content)
            .await
            .map_err(|e| format!("write {path} failed: {e}"))?;
    }
    Ok(())
}

pub(crate) fn ready_summary(container: &ContainerSpec) -> String {
    let Some(publish) = &container.publish else {
        return format!("Ready: {} is up, no host port published", container.name);
    };
    let host = publish.host_ip.as_deref().unwrap_or("0.0.0.0");
    format!(
        "Ready: {} is up, {host}:{} -> container port {}",
        container.name, publish.host, publish.container
    )
}

/// Reads one `docker inspect` line in [`INSPECT_FORMAT`].
pub fn readiness(inspect: &str) -> Readiness {
    let mut fields = inspect.trim().split('|');
    let status = fields.next().unwrap_or_default();
    let restarts: u32 = fields.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    let health = fields.next().unwrap_or_default();

    if matches!(status, "exited" | "dead" | "restarting") || restarts > 0 || health == "unhealthy" {
        return Readiness::Failed(format!("status {status}, {restarts} restarts, health {health:?}"));
    }
    match (status, health) {
        ("running", "healthy") => Readiness::Healthy,
        ("running", "") => Readiness::Running,
        _ => Readiness::Starting,
    }
}

pub async fn bounded<T>(limit: Duration, work: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(limit, work)
        .await
        .unwrap_or_else(|_| Err(format!("restoring timed out after {}s", limit.as_secs())))
}
