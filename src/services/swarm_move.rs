//! Guided move of a Swarm service's data between two nodes: stop, copy, verify, repin.
//!
//! The source is only ever read. Nothing on either node's volumes is deleted: the old copy stays
//! for the user to remove, and data replaced on the destination is renamed aside.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

use laravel::cache;
use laravel::model::update;
use laravel::prelude::*;
use os::OsCli;
use os::archive::tar::TarCompression;
use os::dir::DirWalkOutput;
use os::docker::DockerCli;
use os::docker::core::types::NodeAvailability;
use os::docker::query::filter::{ContainerFilter, ContainerStatus};
use os::exec::{CommandExecutor, ExecStreamEvent};
use os::file::FileMode;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::actions::deployments::operation_lock;
use crate::models::{
    Deployment, DeploymentStatus, Server, ServerStatus, ServerTransport, Service, ServiceKind, ServiceMount,
};
use crate::services::deploy::data_dir;
use crate::services::deploy::swarm::distribute::spreads_across_nodes;
use crate::services::deploy::swarm::settings::{Constraint, ModeKind, SwarmSettings, TargetNode};
use crate::services::deploy::swarm::stack_name;
use crate::services::server_executor::{Route, ServerExecutor};
use crate::services::swarm::{self, NodeState, SwarmNode};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const STOP_CHECKS: usize = 60;
const STOP_INTERVAL: Duration = Duration::from_secs(2);
const STAGING_ROOT: &str = "/opt/openoxide/moves";
const SERVICE_LABEL: &str = "com.docker.swarm.service.name";
/// The archive passes through the panel's memory.
const DEFAULT_MAX_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveStep {
    Preflight,
    Stop,
    Copy,
    Verify,
    Repin,
}

impl MoveStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preflight => "pre-flight check",
            Self::Stop => "stop",
            Self::Copy => "copy",
            Self::Verify => "verify",
            Self::Repin => "repin",
        }
    }
}

/// A move that did not reach the repin; the service is still pinned where it was.
#[derive(Debug)]
pub struct MoveError {
    pub step: MoveStep,
    pub message: String,
    pub recovery: String,
}

impl fmt::Display for MoveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Data move failed at {}: {} {}",
            self.step.as_str(),
            self.message,
            self.recovery
        )
    }
}

impl std::error::Error for MoveError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataSource {
    Directory(String),
    Volume(String),
}

#[derive(Clone, Debug)]
pub struct MovedData {
    pub data: DataSource,
    /// The old copy, kept on the source node for manual cleanup.
    pub source_path: String,
    pub destination_path: String,
    pub bytes: u64,
    /// What the destination held before an overwrite, renamed aside on that node.
    pub replaced_path: Option<String>,
}

/// The service is repinned and left stopped: it must be deployed to start on the new node.
#[derive(Debug)]
pub struct MoveOutcome {
    pub items: Vec<MovedData>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MovePlan {
    service_id: u64,
    source: Server,
    destination: Server,
    overwrite: bool,
    max_bytes: u64,
}

impl MovePlan {
    pub fn new(service_id: u64, source: Server, destination: Server) -> Self {
        Self {
            service_id,
            source,
            destination,
            overwrite: false,
            max_bytes: DEFAULT_MAX_BYTES,
        }
    }

    /// Accept a destination that already holds data; it is renamed aside, not merged or deleted.
    pub fn overwrite_destination(mut self) -> Self {
        self.overwrite = true;
        self
    }

    pub fn max_bytes(mut self, bytes: u64) -> Self {
        self.max_bytes = bytes;
        self
    }
}

pub async fn move_service_data(plan: MovePlan) -> Result<MoveOutcome, MoveError> {
    let busy = || {
        refused("The service is being deployed or changed.".to_string()).with_recovery("Wait for it, then try again.")
    };
    let lock = cache::lock(&operation_lock(plan.service_id), 2.hours()).map_err(|e| refused(e.to_string()))?;
    lock.get(async || {
        let deploying = Deployment::query()
            .filter(Deployment::service_id.eq(plan.service_id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
            .exists()
            .await?;
        Ok::<_, laravel::Error>(if deploying { Err(busy()) } else { run(&plan).await })
    })
    .await
    .map_err(|e| refused(e.to_string()))?
    .unwrap_or_else(|| Err(busy()))
}

fn refused(message: String) -> MoveError {
    MoveError {
        step: MoveStep::Preflight,
        message,
        recovery: "Nothing was changed.".into(),
    }
}

impl MoveError {
    fn with_recovery(mut self, recovery: &str) -> Self {
        self.recovery = recovery.into();
        self
    }
}

struct Node {
    exec: ServerExecutor,
    shell: CommandExecutor,
}

impl Node {
    async fn open(server: &Server) -> Result<Self, String> {
        let unreachable = |error: String| format!("Cannot reach {}: {error}", server.name);
        let mut exec = ServerExecutor::new(server).map_err(unreachable)?;
        // Without the link in this process, agent output is stored as trimmed text, which would
        // corrupt an archive.
        if exec.route() == Route::Grpc
            && server.transport == ServerTransport::Auto
            && exec.grpc_client().await.is_none()
        {
            let mut over_ssh = server.clone();
            over_ssh.transport = ServerTransport::Ssh;
            exec = ServerExecutor::new(&over_ssh).map_err(unreachable)?;
        }
        let shell = exec.script_executor().await.map_err(unreachable)?;
        Ok(Self { exec, shell })
    }

    fn os(&self) -> OsCli<'_> {
        OsCli::new(&self.shell)
    }

    fn docker(&self) -> DockerCli {
        self.exec.docker(COMMAND_TIMEOUT)
    }

    async fn is_dir(&self, path: &str) -> bool {
        self.os().dir(path).exists().run().await.is_ok()
    }

    /// Everything under `path`, relative to it, with its size.
    async fn walk(&self, path: &str, files_only: bool) -> Result<BTreeMap<String, u64>, String> {
        let mut walk = self
            .os()
            .dir(path)
            .walk()
            .min_depth(1)
            .output(DirWalkOutput::PathSizeModifiedEpoch);
        if files_only {
            walk = walk.type_file();
        }
        let listed = walk.run().await.map_err(|e| format!("Could not list {path}: {e}"))?;
        let prefix = format!("{}/", path.trim_end_matches('/'));
        listed
            .stdout
            .lines()
            .filter(|line| !line.is_empty())
            .map(|line| {
                let mut fields = line.rsplitn(3, '\t').skip(1);
                let size = fields.next().and_then(|size| size.parse().ok());
                let name = fields.next().and_then(|name| name.strip_prefix(&prefix));
                name.zip(size)
                    .map(|(name, size)| (name.to_string(), size))
                    .ok_or_else(|| format!("Unreadable listing of {path}."))
            })
            .collect()
    }

    async fn mountpoint(&self, volume: &str) -> Result<String, String> {
        let inspected = self
            .docker()
            .volumes()
            .inspect(volume)
            .await
            .map_err(|e| format!("Could not inspect volume {volume}: {e}"))?;
        if inspected.driver != "local" || !inspected.mountpoint.starts_with('/') {
            return Err(format!(
                "Volume {volume} is not a local volume; move its data with its driver."
            ));
        }
        Ok(inspected.mountpoint)
    }
}

struct Checked {
    service: Service,
    settings: SwarmSettings,
    control: Server,
    destination_node: SwarmNode,
    source: Node,
    destination: Node,
    items: Vec<Item>,
}

struct Item {
    data: DataSource,
    source_path: String,
    bytes: u64,
}

async fn preflight(plan: &MovePlan) -> Result<Checked, String> {
    let (from, to) = (&plan.source, &plan.destination);
    if from.id == to.id {
        return Err("The source and destination are the same server.".into());
    }
    for server in [from, to] {
        if server.status != ServerStatus::Online {
            return Err(format!("{} is not online.", server.name));
        }
    }
    if from.swarm_cluster_id.is_none() || from.swarm_cluster_id != to.swarm_cluster_id {
        return Err(format!(
            "{} and {} are not in the same Swarm cluster.",
            from.name, to.name
        ));
    }
    let (Some(from_id), Some(to_id)) = (from.swarm_node_id.as_deref(), to.swarm_node_id.as_deref()) else {
        return Err("Both servers need a recorded Swarm node id. Sync the cluster and try again.".into());
    };
    if from_id == to_id {
        return Err("Both servers are the same Swarm node.".into());
    }

    let service = Service::query()
        .find_or_fail(plan.service_id)
        .await
        .map_err(|e| e.to_string())?;
    if !service.on_swarm() || service.is_stack() || service.kind == ServiceKind::Compose {
        return Err("Only a single Swarm app or database can be moved.".into());
    }
    let mut settings = service.swarm()?;
    if settings.mode_kind() != ModeKind::Replicated || spreads_across_nodes(&settings, service.desired_replicas()) {
        return Err("Only a replicated service with a single replica can be moved.".into());
    }

    let control = swarm::resolve(from).await?.control;
    let cluster = swarm::nodes(&swarm::docker(&control)?, None).await?;
    let find = |id: &str, name: &str| {
        cluster
            .iter()
            .find(|node| node.id == id)
            .ok_or_else(|| format!("{name} is no longer in this cluster. Re-sync or re-join it."))
    };
    let source_node = find(from_id, &from.name)?;
    let destination_node = find(to_id, &to.name)?.clone();
    for (node, name) in [(source_node, &from.name), (&destination_node, &to.name)] {
        if node.status != NodeState::Ready {
            return Err(format!("{name} is down."));
        }
    }
    if destination_node.availability != NodeAvailability::Active {
        return Err(format!("{} is drained or paused. Set it to Active first.", to.name));
    }

    swarm::heal_pin(&mut settings, &control, &cluster).await?;
    let holds_data = match settings.pinned_node.as_deref() {
        Some(_) => settings
            .pinned_in(&cluster, None)
            .is_some_and(|node| node.id == source_node.id),
        None => service.server_id == Some(from.id),
    };
    if !holds_data {
        return Err(format!("The service's data is not recorded on {}.", from.name));
    }
    let target = TargetNode::new(&destination_node.id).hostname(&destination_node.hostname);
    if let Some(constraint) = settings
        .placement
        .iter()
        .flat_map(|placement| &placement.constraints)
        .filter_map(|text| Constraint::parse(text))
        .find(|constraint| target.contradicted_by(constraint))
    {
        return Err(format!(
            "The placement constraint `{constraint}` does not allow {}.",
            to.name
        ));
    }

    let source = Node::open(from).await?;
    let destination = Node::open(to).await?;
    let mut items = Vec::new();
    for data in data_of(&service).await? {
        let (source_path, existing) = match &data {
            DataSource::Directory(path) => (path.clone(), Some(path.clone())),
            // A volume the destination does not have yet is created by the copy.
            DataSource::Volume(name) => (source.mountpoint(name).await?, destination.mountpoint(name).await.ok()),
        };
        if !source.is_dir(&source_path).await {
            return Err(format!("{source_path} was not found on {}.", from.name));
        }
        if let Some(path) = existing
            && !plan.overwrite
            && destination.is_dir(&path).await
            && !destination.walk(&path, false).await?.is_empty()
        {
            return Err(not_empty(&path, &to.name));
        }
        let bytes = source.walk(&source_path, true).await?.values().sum();
        items.push(Item {
            data,
            source_path,
            bytes,
        });
    }
    let total: u64 = items.iter().map(|item| item.bytes).sum();
    if total > plan.max_bytes {
        return Err(format!(
            "The data is {total} bytes; a guided move carries at most {} bytes.",
            plan.max_bytes
        ));
    }

    Ok(Checked {
        service,
        settings,
        control,
        destination_node,
        source,
        destination,
        items,
    })
}

fn not_empty(path: &str, server: &str) -> String {
    format!("{path} on {server} already holds data. Choose to overwrite it, or clear it yourself.")
}

async fn data_of(service: &Service) -> Result<Vec<DataSource>, String> {
    let mounts = ServiceMount::query()
        .filter(ServiceMount::service_id.eq(service.id) & ServiceMount::mount_type.ne("file"))
        .get()
        .await
        .map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    if service.kind == ServiceKind::Database {
        data.push(DataSource::Directory(data_dir(service.id)));
    }
    for mount in mounts {
        let item = match mount.mount_type.as_str() {
            "volume" => DataSource::Volume(mount.source),
            "bind" if mount.source.trim_matches('/').is_empty() || mount.source.contains("..") => {
                return Err(format!("The bind mount {} cannot be moved.", mount.source));
            }
            "bind" => DataSource::Directory(mount.source),
            other => return Err(format!("A {other} mount cannot be moved.")),
        };
        if !data.contains(&item) {
            data.push(item);
        }
    }
    if data.is_empty() {
        return Err("This service keeps no data on its node.".into());
    }
    Ok(data)
}

async fn run(plan: &MovePlan) -> Result<MoveOutcome, MoveError> {
    let checked = preflight(plan).await.map_err(refused)?;
    let name = format!("{}_app", stack_name(checked.service.id as i64));
    let control = swarm::docker(&checked.control).map_err(refused)?;
    let replicas = replicas_of(&control, &name).await.map_err(refused)?;

    let mut replaced = Vec::new();
    let moved = async {
        stop(&control, &checked.source, &name)
            .await
            .map_err(|e| (MoveStep::Stop, e))?;
        let mut items = Vec::new();
        for (index, item) in checked.items.iter().enumerate() {
            items.push(transfer(plan, &checked, index, item, &mut replaced).await?);
        }
        repin(plan, &checked).await.map_err(|e| (MoveStep::Repin, e))?;
        Ok::<_, (MoveStep, String)>(items)
    }
    .await;

    match moved {
        Ok(items) => Ok(MoveOutcome {
            items,
            warnings: vec![
                format!(
                    "The service is stopped. Deploy it to start it on {}.",
                    plan.destination.name
                ),
                format!(
                    "The old copy is still on {}; remove it once the service is verified.",
                    plan.source.name
                ),
            ],
        }),
        Err((step, message)) => {
            let restarted = control.services().scale().detach().service(&name, replicas).run().await;
            let mut recovery = format!(
                "The service is still pinned to {} and its data is untouched. ",
                plan.source.name
            );
            match restarted {
                Ok(_) => recovery.push_str(&format!("It was scaled back to {replicas}.")),
                Err(error) => recovery.push_str(&format!(
                    "It could not be restarted ({error}); start it, or scale {name} to {replicas}."
                )),
            }
            if step != MoveStep::Stop {
                recovery.push_str(&format!(
                    " {} may hold a partial copy; a retry needs the overwrite option.",
                    plan.destination.name
                ));
            }
            if !replaced.is_empty() {
                recovery.push_str(&format!(" Its earlier data is at {}.", replaced.join(", ")));
            }
            Err(MoveError {
                step,
                message,
                recovery,
            })
        }
    }
}

async fn replicas_of(control: &DockerCli, name: &str) -> Result<u32, String> {
    let inspected = control
        .services()
        .inspect(name)
        .await
        .map_err(|e| format!("Could not inspect {name}; deploy the service first: {e}"))?;
    inspected
        .spec
        .mode
        .get("Replicated")
        .and_then(|mode| mode["Replicas"].as_u64())
        .and_then(|replicas| u32::try_from(replicas).ok())
        .ok_or_else(|| format!("Swarm service {name} is not replicated."))
}

async fn stop(control: &DockerCli, source: &Node, name: &str) -> Result<(), String> {
    control
        .services()
        .scale()
        .detach()
        .service(name, 0)
        .run()
        .await
        .map_err(|e| format!("Could not stop {name}: {e}"))?;
    for _ in 0..STOP_CHECKS {
        let running = source
            .docker()
            .containers()
            .ps()
            .filter(ContainerFilter::Status(ContainerStatus::Running))
            .filter(ContainerFilter::Label(SERVICE_LABEL.into(), name.into()))
            .list()
            .await
            .map_err(|e| e.to_string())?;
        if running.is_empty() {
            return Ok(());
        }
        tokio::time::sleep(STOP_INTERVAL).await;
    }
    Err(format!("{name} did not stop in time."))
}

async fn transfer(
    plan: &MovePlan,
    checked: &Checked,
    index: usize,
    item: &Item,
    replaced: &mut Vec<String>,
) -> Result<MovedData, (MoveStep, String)> {
    let run = laravel::str::random(12);
    let staging_dir = format!("{STAGING_ROOT}/{}", plan.service_id);
    let staging = format!("{staging_dir}/{run}-{index}.tar");

    let copied = copy(plan, checked, item, &run, &staging_dir, &staging, replaced).await;
    for node in [&checked.source, &checked.destination] {
        if let Err(error) = node.os().file(staging.as_str()).delete().run().await {
            tracing::warn!(%error, %staging, "could not remove the move archive");
        }
    }
    let destination_path = copied.map_err(|e| (MoveStep::Copy, e))?;

    let bytes = verify(checked, &item.source_path, &destination_path)
        .await
        .map_err(|e| (MoveStep::Verify, e))?;
    Ok(MovedData {
        data: item.data.clone(),
        source_path: item.source_path.clone(),
        destination_path: destination_path.clone(),
        bytes,
        replaced_path: replaced
            .iter()
            .find(|path| path.starts_with(&format!("{destination_path}.before-move-")))
            .cloned(),
    })
}

/// Copies one item and returns where it landed on the destination.
async fn copy(
    plan: &MovePlan,
    checked: &Checked,
    item: &Item,
    run: &str,
    staging_dir: &str,
    staging: &str,
    replaced: &mut Vec<String>,
) -> Result<String, String> {
    let (source, destination) = (&checked.source, &checked.destination);
    for node in [source, destination] {
        node.os()
            .dir(staging_dir)
            .create()
            .mode(FileMode::OwnerReadWriteExecute)
            .run()
            .await
            .map_err(|e| format!("Could not create {staging_dir}: {e}"))?;
    }

    source
        .os()
        .archive(staging)
        .tar()
        .compression(TarCompression::None)
        .create()
        .numeric_owner()
        .entry_from(item.source_path.as_str(), ".")
        .run()
        .await
        .map_err(|e| format!("Could not archive {}: {e}", item.source_path))?;
    let archive = download(source, staging, plan.max_bytes).await?;
    let digest = format!("{:x}", Sha256::digest(&archive));
    source
        .os()
        .file(staging)
        .verify_sha256(digest.as_str())
        .run()
        .await
        .map_err(|e| format!("The archive was damaged on its way from {}: {e}", plan.source.name))?;
    destination.exec.upload(staging, archive).await?;
    destination
        .os()
        .file(staging)
        .verify_sha256(digest.as_str())
        .run()
        .await
        .map_err(|e| format!("The archive was damaged on its way to {}: {e}", plan.destination.name))?;

    let path = match &item.data {
        DataSource::Directory(path) => path.clone(),
        DataSource::Volume(name) => {
            destination
                .docker()
                .volumes()
                .create(name.as_str())
                .run()
                .await
                .map_err(|e| format!("Could not create volume {name}: {e}"))?;
            destination.mountpoint(name).await?
        }
    };
    let create = |what: String| async move {
        destination
            .os()
            .dir(what.as_str())
            .create()
            .run()
            .await
            .map_err(|e| format!("Could not create {what}: {e}"))
    };
    create(path.clone()).await?;
    if !destination.walk(&path, false).await?.is_empty() {
        if !plan.overwrite {
            return Err(not_empty(&path, &plan.destination.name));
        }
        let aside = format!("{}.before-move-{run}", path.trim_end_matches('/'));
        destination
            .os()
            .file(path.as_str())
            .move_to(aside.as_str())
            .execute()
            .await
            .map_err(|e| format!("Could not set the data in {path} aside: {e}"))?;
        replaced.push(aside);
        create(path.clone()).await?;
    }

    destination
        .os()
        .archive(staging)
        .tar()
        .compression(TarCompression::None)
        .extract_to(path.as_str())
        .numeric_owner()
        .preserve_permissions()
        .run()
        .await
        .map_err(|e| format!("Could not extract into {path}: {e}"))?;
    Ok(path)
}

async fn download(node: &Node, path: &str, limit: u64) -> Result<Vec<u8>, String> {
    let (sender, mut events) = mpsc::channel(64);
    let read = node.shell.run_stream("cat", [path], sender);
    let collect = async {
        let mut bytes = Vec::new();
        while let Some(event) = events.recv().await {
            if let ExecStreamEvent::Stdout(chunk) = event {
                bytes.extend(chunk);
                // Tar pads and adds headers, so the archive may be somewhat larger than its files.
                if bytes.len() as u64 > limit.saturating_mul(2).saturating_add(1024 * 1024) {
                    return Err("The archive is larger than a guided move carries.".to_string());
                }
            }
        }
        Ok(bytes)
    };
    let (status, bytes) = tokio::join!(read, collect);
    let bytes = bytes?;
    let status = status.map_err(|e| format!("Could not read {path}: {e}"))?;
    if !status.success() {
        return Err(format!("Could not read {path}."));
    }
    Ok(bytes)
}

/// The destination must hold the same entries, with files of the same size.
async fn verify(checked: &Checked, source_path: &str, destination_path: &str) -> Result<u64, String> {
    if !checked.destination.is_dir(destination_path).await {
        return Err(format!("{destination_path} does not exist after the copy."));
    }
    let names = |listed: BTreeMap<String, u64>| listed.into_keys().collect::<BTreeSet<_>>();
    let wanted = names(checked.source.walk(source_path, false).await?);
    let found = names(checked.destination.walk(destination_path, false).await?);
    if wanted != found {
        return Err(format!(
            "{destination_path} holds {} entries that do not match the {} in {source_path}.",
            found.len(),
            wanted.len()
        ));
    }
    let wanted = checked.source.walk(source_path, true).await?;
    if wanted != checked.destination.walk(destination_path, true).await? {
        return Err(format!("File sizes in {destination_path} differ from {source_path}."));
    }
    Ok(wanted.values().sum())
}

/// One row update, so the server and the pin can never disagree.
async fn repin(plan: &MovePlan, checked: &Checked) -> Result<(), String> {
    let mut stored = Service::query()
        .find_or_fail(plan.service_id)
        .await
        .map_err(|e| e.to_string())?;
    if stored.server_id != checked.service.server_id || stored.swarm_settings != checked.service.swarm_settings {
        return Err("The service was changed during the move.".into());
    }
    let mut settings = checked.settings.clone();
    settings.pinned_node = Some(checked.destination_node.hostname.clone());
    settings.pinned_node_id = Some(checked.destination_node.id.clone());
    settings.pinned_server_id = Some(plan.destination.id);
    update!(stored {
        server_id: Some(plan.destination.id),
        swarm_settings: Some(settings.to_json()),
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(())
}
