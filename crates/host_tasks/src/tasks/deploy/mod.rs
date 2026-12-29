//! The standalone container's part of a deployment: everything between knowing which image to run
//! and it being ready. The panel decides what runs, keeps the records and routes the domains.

mod compose;
mod postgres;
mod rollout;
mod routing;

use std::fmt;
use std::time::Duration;

use os::OsCli;
use os::docker::DockerCli;
use os::docker::core::{Mount, Port};
use os::docker::handles::RestartPolicy;
use os::file::FileMode;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::runtime::stream::follow;
use crate::{DeployError, ctx, emit, host_task, is_transient, retry};

pub use compose::{
    ComposeFiles, ComposeState, RolloutPhase, SWARM_DEFAULT_MONITOR_NS, SWARM_MIN_UPDATE_TIMEOUT_MS, SWARM_POLL_MS,
    SWARM_UPDATE_TIMEOUT_BUFFER_MS, compose_state, is_stale_network_error, rollout_phase_ms, rollout_window_ms,
    stack_services, swarm_failure_message,
};
pub use postgres::{create_statements_extension, postgres_data_path};
pub use rollout::{
    ContainerSpec, HEALTHCHECK_FORMAT, Healthcheck, Publish, Readiness, RolloutStage, RuntimeOptions,
    STARTUP_LOG_LINES, bounded, ensure_dir, ensure_network, readiness, ready_limit, restore_previous, start_previous,
    trial_name,
};
use rollout::{Limits, roll_out};

/// A registry password or other value that must not be printed. It travels only inside a task.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegistrySignIn {
    pub host: String,
    pub username: String,
    pub password: Secret,
}

/// Where the image to run comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum ImageSource {
    /// Built on this machine just before.
    Built,
    Pulled,
    /// A rollback to an image that has to be here already.
    Kept,
    /// A pulled database image, with its data kept in `data_dir`.
    Database {
        data_dir: String,
        postgres: bool,
    },
}

/// Puts `container` in place of the one running, keeping that one unless the new one comes up.
#[host_task]
pub async fn rollout_container(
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

/// A failed pull fails the deployment, as an older image on the host may not be what was asked for.
#[host_task]
pub async fn pull_image(image: String) -> Result<(), String> {
    pull(&ctx::docker(), &image).await
}

async fn pull(docker: &DockerCli, image: &str) -> Result<(), String> {
    emit::step(format!("Pulling image {image}"));
    let images = docker.images();
    let mut delays = retry::delays();
    loop {
        let pull = images.pull(image).cancel_with(CancellationToken::new());
        match follow(|sender| pull.stream(sender)).await {
            Ok(()) => return Ok(()),
            Err(error) => match delays.next().filter(|_| is_transient(&error)) {
                Some(delay) => {
                    emit::step("Pull was interrupted; trying again");
                    tokio::time::sleep(delay).await;
                }
                None => return Err(DeployError::Pull(error).into()),
            },
        }
    }
}

pub async fn docker_login(docker: &DockerCli, host: &str, username: &str, password: &str) -> Result<(), String> {
    let system = docker.system();
    retry::transient(|| {
        // Docker Hub is the CLI's default and rejects its own host name here.
        let mut login = system.login().username(username).password(password);
        if host != "docker.io" {
            login = login.registry(host);
        }
        login.run()
    })
    .await
    .map_err(DeployError::Login)?;
    Ok(())
}

async fn write_mount_files(cli: &OsCli<'_>, container: &ContainerSpec) -> Result<(), String> {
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

fn ready_summary(container: &ContainerSpec) -> String {
    let Some(publish) = &container.publish else {
        return format!("Ready: {} is up, no host port published", container.name);
    };
    let host = publish.host_ip.as_deref().unwrap_or("0.0.0.0");
    format!(
        "Ready: {} is up, {host}:{} -> container port {}",
        container.name, publish.host, publish.container
    )
}

/// `docker compose up` for a project already written to this machine, or the user's own compose
/// command, then waits for its containers to stay up.
#[host_task]
pub async fn compose_up(
    files: ComposeFiles,
    custom: Vec<String>,
    build: bool,
    pull: bool,
    ready_cap_secs: u32,
) -> Result<(), String> {
    let cap = Duration::from_secs(ready_cap_secs.into());
    compose::up(&ctx::docker(), &files, &custom, build, pull, cap).await
}

/// `docker stack deploy` of a compose file, then waits for every service to converge. The variables
/// are only ever passed to the process.
#[host_task]
pub async fn deploy_stack(
    project: String,
    file: String,
    overrides: Vec<String>,
    flags: Vec<String>,
    env: Vec<(String, Secret)>,
) -> Result<(), String> {
    compose::deploy_stack(&ctx::docker(), &project, &file, &overrides, &flags, &env).await
}

/// Puts a proxy route file in place, or removes it without `config`. The config may hold password
/// hashes.
#[host_task]
pub async fn write_proxy_route(dir: String, file: String, config: Option<Secret>) -> Result<(), String> {
    routing::write(&ctx::os().cli(), &dir, &file, config.as_ref()).await
}

/// Replaces the proxy container, so that the host is not left without one by a dropped link.
#[host_task]
#[allow(clippy::too_many_arguments)]
pub async fn replace_proxy_container(
    name: String,
    image: String,
    network: String,
    ports: Vec<Port>,
    mounts: Vec<Mount>,
    restart: RestartPolicy,
    extra_network: Option<String>,
) -> Result<(), String> {
    let proxy = routing::Proxy {
        name,
        image,
        network,
        ports,
        mounts,
        restart,
        extra_network,
    };
    routing::replace(&ctx::docker(), proxy).await
}
