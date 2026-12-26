//! What each Swarm node holds and what runs on it, stored with the cluster snapshot.

use std::collections::BTreeMap;

use os::docker::query::filter::{TaskDesiredState, TaskFilter};
use os::docker::{DockerCli, NodeInspect, TaskInspect, TaskSummary};
use serde::{Deserialize, Serialize};

use crate::services::swarm::SwarmNode;

/// Keeps one `docker inspect` well inside the host agent's argument limit.
const INSPECT_BATCH: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeWorkload {
    pub nano_cpus: u64,
    pub memory_bytes: u64,
    pub reserved_nano_cpus: u64,
    pub reserved_memory_bytes: u64,
    pub running_tasks: u32,
    pub services: Vec<WorkloadService>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkloadService {
    /// `None` when the viewer may not see what runs here.
    pub name: Option<String>,
    pub running_tasks: u32,
}

/// Workload is extra detail: a failed read leaves it out rather than failing the node list.
pub async fn read(docker: &DockerCli, nodes: &[SwarmNode]) -> BTreeMap<String, NodeWorkload> {
    collect(docker, nodes).await.unwrap_or_else(|error| {
        tracing::warn!(%error, "Could not read the Swarm workload");
        BTreeMap::new()
    })
}

async fn collect(docker: &DockerCli, nodes: &[SwarmNode]) -> Result<BTreeMap<String, NodeWorkload>, String> {
    let ids: Vec<String> = nodes.iter().map(|node| node.id.clone()).collect();
    let inspected = docker
        .nodes()
        .inspect_all(&ids)
        .await
        .map_err(|error| error.to_string())?;
    let mut rows = Vec::new();
    for id in &ids {
        let listed = docker
            .nodes()
            .ps(id)
            .filter(TaskFilter::desired_state(TaskDesiredState::Running))
            .run_json()
            .await
            .map_err(|error| error.to_string())?;
        rows.extend(listed);
    }
    let task_ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let mut tasks = Vec::new();
    for batch in task_ids.chunks(INSPECT_BATCH) {
        tasks.extend(
            docker
                .tasks()
                .inspect_all(batch)
                .await
                .map_err(|error| error.to_string())?,
        );
    }

    Ok(summarise(&inspected, &rows, &tasks))
}

/// `rows` come from `node ps`, which alone carries task names; their ids are shortened.
pub fn summarise(nodes: &[NodeInspect], rows: &[TaskSummary], tasks: &[TaskInspect]) -> BTreeMap<String, NodeWorkload> {
    nodes
        .iter()
        .map(|node| {
            let capacity = node.description.resources;
            let mut workload = NodeWorkload {
                nano_cpus: capacity.nano_cpus,
                memory_bytes: capacity.memory_bytes,
                ..NodeWorkload::default()
            };
            let mut services: BTreeMap<&str, u32> = BTreeMap::new();
            for task in tasks.iter().filter(|task| task.node_id == node.id) {
                let reserved = task.spec.resources.reservations;
                workload.reserved_nano_cpus += reserved.nano_cpus;
                workload.reserved_memory_bytes += reserved.memory_bytes;
                if task.status.state != "running" {
                    continue;
                }
                workload.running_tasks += 1;
                if let Some(row) = rows
                    .iter()
                    .find(|row| !row.id.is_empty() && task.id.starts_with(&row.id))
                {
                    *services.entry(service_of(&row.name)).or_default() += 1;
                }
            }
            workload.services = services
                .into_iter()
                .map(|(name, running_tasks)| WorkloadService {
                    name: Some(name.to_string()),
                    running_tasks,
                })
                .collect();
            (node.id.clone(), workload)
        })
        .collect()
}

/// A task is named `<service>.<slot>`, or `<service>.<node id>` for a global service.
fn service_of(task: &str) -> &str {
    task.rsplit_once('.').map_or(task, |(service, _)| service)
}

/// Drops what belongs to hidden nodes. A cluster that spans workspaces also loses service names,
/// since another workspace's apps can run on a node this one sees.
pub fn conceal(workloads: &mut BTreeMap<String, NodeWorkload>, shown: &[SwarmNode], spans_workspaces: bool) {
    workloads.retain(|id, _| shown.iter().any(|node| &node.id == id));
    if spans_workspaces {
        for service in workloads.values_mut().flat_map(|workload| &mut workload.services) {
            service.name = None;
        }
    }
}
