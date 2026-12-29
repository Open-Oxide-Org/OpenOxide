//! Everything one view of a host's Docker reads, gathered where Docker is so that a remote caller
//! needs one round trip. The same commands run over SSH when there is no host to gather them.

use serde::{Deserialize, Serialize};

use super::{DockerCli, ImageSummary, NetworkInspect, VolumeInspect};
use crate::exec::{ExecError, ExecResult};

/// The host agent refuses a command with more than 128 arguments.
pub const IDS_PER_COMMAND: usize = 100;
/// Only what a container row shows: a whole inspect report would be cut by the agent mailbox.
pub const ROW_FORMAT: &str = r#"{"id":{{json .ID}},"name":{{json .Name}},"state":{{json .State.Status}},"health":{{with .State.Health}}{{json .Status}}{{else}}""{{end}},"image":{{json .Config.Image}},"started_at":{{json .State.StartedAt}},"ports":{{json .NetworkSettings.Ports}},"service_label":{{json (index .Config.Labels "openoxide.service_id")}},"project":{{json (index .Config.Labels "com.docker.compose.project")}},"working_dir":{{json (index .Config.Labels "com.docker.compose.project.working_dir")}},"stack":{{json (index .Config.Labels "com.docker.stack.namespace")}},"swarm_task":{{json (index .Config.Labels "com.docker.swarm.task.id")}}}"#;
/// One container, running or not, and everything it keeps in use.
const ATTACHMENT_FORMAT: &str = r#"{"name":{{json .Name}},"image":{{json .Image}},"mounts":{{json .Mounts}},"networks":{{json .NetworkSettings.Networks}},"service_label":{{json (index .Config.Labels "openoxide.service_id")}},"project":{{json (index .Config.Labels "com.docker.compose.project")}},"working_dir":{{json (index .Config.Labels "com.docker.compose.project.working_dir")}},"stack":{{json (index .Config.Labels "com.docker.stack.namespace")}},"swarm_task":{{json (index .Config.Labels "com.docker.swarm.task.id")}}}"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InventoryKind {
    Containers,
    Images,
    Networks,
    Volumes,
}

/// What was read; only the parts its [`InventoryKind`] needs are filled.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Inventory {
    /// One [`ROW_FORMAT`] line per container.
    pub rows: Vec<String>,
    /// What each container keeps in use, one line per container.
    pub attachments: Vec<String>,
    /// Containers listed for `attachments`: fewer lines than this is a report cut short.
    pub attached: usize,
    pub images: Vec<ImageSummary>,
    pub networks: Vec<NetworkInspect>,
    pub volumes: Vec<VolumeInspect>,
}

/// Docker refused because something listed a moment ago is gone.
pub fn vanished(error: &ExecError) -> bool {
    matches!(error, ExecError::CommandFailed { stderr, .. } if stderr.contains("No such "))
}

/// Reads again once when an object was removed between listing it and reading it.
macro_rules! settled {
    ($read:expr) => {
        match $read.await {
            Err(error) if vanished(&error) => $read.await,
            result => result,
        }
    };
}

pub async fn read(docker: &DockerCli, kind: InventoryKind) -> ExecResult<Inventory> {
    let mut inventory = Inventory::default();
    match kind {
        InventoryKind::Containers => inventory.rows = settled!(rows(docker))?,
        InventoryKind::Images => {
            let (images, attached) =
                tokio::try_join!(async { docker.images().list().no_trunc().list().await }, async {
                    settled!(attachments(docker))
                },)?;
            inventory.images = images;
            (inventory.attachments, inventory.attached) = attached;
        }
        InventoryKind::Networks => {
            let (networks, attached) = tokio::try_join!(async { settled!(networks(docker)) }, async {
                settled!(attachments(docker))
            })?;
            inventory.networks = networks;
            (inventory.attachments, inventory.attached) = attached;
        }
        InventoryKind::Volumes => {
            let (volumes, attached) = tokio::try_join!(async { settled!(volumes(docker)) }, async {
                settled!(attachments(docker))
            })?;
            inventory.volumes = volumes;
            (inventory.attachments, inventory.attached) = attached;
        }
    }
    Ok(inventory)
}

async fn ids(docker: &DockerCli) -> ExecResult<Vec<String>> {
    let listed = docker.containers().ps().all().quiet().run().await?.stdout;
    Ok(listed.split_whitespace().map(str::to_string).collect())
}

/// One output line per container, a hundred containers per command.
pub async fn inspect_lines(docker: &DockerCli, ids: &[String], format: &str) -> ExecResult<Vec<String>> {
    let mut lines = Vec::new();
    for chunk in ids.chunks(IDS_PER_COMMAND) {
        let output = docker
            .containers()
            .inspect_cmd(chunk[0].as_str())
            .containers(chunk[1..].iter().map(String::as_str))
            .format(format)
            .run()
            .await?;
        lines.extend(
            output
                .stdout
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_string),
        );
    }
    Ok(lines)
}

async fn rows(docker: &DockerCli) -> ExecResult<Vec<String>> {
    let ids = ids(docker).await?;
    inspect_lines(docker, &ids, ROW_FORMAT).await
}

async fn attachments(docker: &DockerCli) -> ExecResult<(Vec<String>, usize)> {
    let ids = ids(docker).await?;
    let lines = inspect_lines(docker, &ids, ATTACHMENT_FORMAT).await?;
    Ok((lines, ids.len()))
}

async fn networks(docker: &DockerCli) -> ExecResult<Vec<NetworkInspect>> {
    let listed = docker.networks().list().no_trunc().list().await?;
    let ids: Vec<String> = listed.into_iter().map(|network| network.id).collect();
    let mut networks = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(IDS_PER_COMMAND) {
        let batch = docker
            .networks()
            .inspect_cmd(chunk[0].as_str())
            .networks(chunk[1..].iter().map(String::as_str))
            .list()
            .await?;
        networks.extend(batch);
    }
    Ok(networks)
}

/// A command at a time, so that the host agent's exec policy accepts it over the fallback path.
async fn volumes(docker: &DockerCli) -> ExecResult<Vec<VolumeInspect>> {
    let listed = docker.volumes().list().list().await?;
    let names: Vec<String> = listed.into_iter().map(|volume| volume.name).collect();
    let mut volumes = Vec::with_capacity(names.len());
    for chunk in names.chunks(IDS_PER_COMMAND) {
        let batch = docker
            .volumes()
            .inspect_cmd(chunk[0].as_str())
            .volumes(chunk[1..].iter().map(String::as_str))
            .list()
            .await?;
        volumes.extend(batch);
    }
    Ok(volumes)
}
