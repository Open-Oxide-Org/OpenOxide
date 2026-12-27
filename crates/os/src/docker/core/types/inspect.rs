use crate::docker::core::types::NodeRole;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + serde::Deserialize<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ObjectVersion {
    pub index: u64,
}

// ==========================================
// 1. Container Inspect Schema
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspect {
    #[serde(rename = "Id")]
    pub id: String,
    pub created: String,
    pub path: String,
    pub args: Vec<String>,
    pub state: ContainerInspectState,
    pub image: String,
    pub name: String,
    pub restart_count: i64,
    pub driver: String,
    pub platform: String,
    pub mount_label: String,
    pub process_label: String,
    #[serde(rename = "ExecIDs")]
    pub exec_ids: Vec<String>,
    pub host_config: serde_json::Value,
    pub config: ContainerInspectConfig,
    pub network_settings: ContainerInspectNetworkSettings,
    pub mounts: Vec<ContainerInspectMount>,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspectState {
    pub status: String,
    pub running: bool,
    pub paused: bool,
    pub restarting: bool,
    #[serde(rename = "OOMKilled")]
    pub oom_killed: bool,
    pub dead: bool,
    pub pid: i64,
    pub exit_code: i32,
    pub error: String,
    pub started_at: String,
    pub finished_at: String,
    #[serde_with(skip_apply)]
    #[serde(default)]
    pub health: Option<ContainerHealthInspect>,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerHealthInspect {
    pub status: String,
    pub failing_streak: i64,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspectConfig {
    pub hostname: String,
    pub domainname: String,
    pub user: String,
    pub env: Vec<String>,
    pub cmd: Vec<String>,
    pub image: String,
    pub working_dir: String,
    pub entrypoint: Vec<String>,
    pub labels: HashMap<String, String>,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspectNetworkSettings {
    #[serde(rename = "IPAddress")]
    pub ip_address: String,
    #[serde(rename = "IPPrefixLen")]
    pub ip_prefix_len: u32,
    #[serde(rename = "Gateway")]
    pub gateway: String,
    #[serde(rename = "MacAddress")]
    pub mac_address: String,
    pub ports: HashMap<String, Option<Vec<ContainerInspectPortBinding>>>,
    pub networks: HashMap<String, serde_json::Value>,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspectPortBinding {
    #[serde(rename = "HostIp")]
    pub host_ip: String,
    #[serde(rename = "HostPort")]
    pub host_port: String,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspectMount {
    #[serde(rename = "Type")]
    pub mount_type: String,
    pub name: String,
    pub source: String,
    pub destination: String,
    pub driver: String,
    pub mode: String,
    #[serde(rename = "RW")]
    pub rw: bool,
    pub propagation: String,
}

// ==========================================
// 2. Swarm Service Inspect Schema
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ServiceInspect {
    #[serde(rename = "ID")]
    pub id: String,
    pub version: ObjectVersion,
    pub created_at: String,
    pub updated_at: String,
    pub spec: ServiceSpec,
    pub endpoint: ServiceEndpoint,
    /// Absent until the service has been updated at least once.
    #[serde_with(skip_apply)]
    #[serde(default)]
    pub update_status: Option<ServiceUpdateStatus>,
}

impl ServiceInspect {
    /// `Spec.TaskTemplate.ForceUpdate`, which only ever changes when a caller bumps it.
    pub fn force_update(&self) -> u64 {
        self.spec.task_template["ForceUpdate"].as_u64().unwrap_or(0)
    }
}

/// `UpdateStatus` of `docker service inspect`.
#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ServiceUpdateStatus {
    pub state: String,
    pub message: String,
    pub started_at: String,
    pub completed_at: String,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ServiceSpec {
    pub name: String,
    pub labels: HashMap<String, String>,
    pub mode: HashMap<String, serde_json::Value>,
    pub task_template: serde_json::Value,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ServiceEndpoint {
    pub spec: serde_json::Value,
    pub ports: Vec<serde_json::Value>,
}

// ==========================================
// 3. Network Inspect Schema
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct NetworkInspect {
    #[serde(rename = "Id")]
    pub id: String,
    pub name: String,
    pub created: String,
    pub scope: String,
    pub driver: String,
    #[serde(rename = "EnableIPv6")]
    pub enable_ipv6: bool,
    pub internal: bool,
    pub attachable: bool,
    pub ingress: bool,
    #[serde(rename = "IPAM")]
    pub ipam: serde_json::Value,
    pub containers: HashMap<String, serde_json::Value>,
    pub options: HashMap<String, String>,
    pub labels: HashMap<String, String>,
}

// ==========================================
// 4. Volume Inspect Schema
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct VolumeInspect {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub created_at: String,
    pub status: HashMap<String, serde_json::Value>,
    pub labels: HashMap<String, String>,
    pub scope: String,
    pub options: HashMap<String, String>,
}

// ==========================================
// 5. Image Inspect Schema
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct ImageInspect {
    #[serde(rename = "Id")]
    pub id: String,
    pub repo_tags: Vec<String>,
    pub repo_digests: Vec<String>,
    pub created: String,
    pub size: u64,
    pub virtual_size: u64,
    pub architecture: String,
    pub os: String,
    pub config: ContainerInspectConfig,
}

// ==========================================
// 6. Node Inspect Schema
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct NodeInspect {
    #[serde(rename = "ID")]
    pub id: String,
    pub version: ObjectVersion,
    pub created_at: String,
    pub updated_at: String,
    pub spec: NodeSpec,
    pub description: NodeDescription,
    pub status: NodeStatus,
    /// Only present for manager nodes — absent entirely for workers.
    #[serde_with(skip_apply)]
    #[serde(default)]
    pub manager_status: Option<NodeManagerStatus>,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct NodeDescription {
    pub hostname: String,
    pub engine: NodeEngine,
    pub resources: ResourceQuantity,
}

/// CPU and memory as the engine states them: a node's capacity or a task's reservation.
#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResourceQuantity {
    #[serde(rename = "NanoCPUs")]
    pub nano_cpus: u64,
    #[serde(rename = "MemoryBytes")]
    pub memory_bytes: u64,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct NodeEngine {
    pub engine_version: String,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct NodeManagerStatus {
    #[serde_with(skip_apply)]
    #[serde(default)]
    pub leader: bool,
    pub reachability: String,
    pub addr: String,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct NodeSpec {
    pub name: String,
    pub labels: HashMap<String, String>,
    pub role: NodeRole,
    pub availability: String,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct NodeStatus {
    pub state: String,
    pub addr: String,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct TaskInspect {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "NodeID")]
    pub node_id: String,
    pub spec: TaskSpec,
    pub status: TaskStatus,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct TaskSpec {
    pub resources: TaskResources,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct TaskResources {
    pub reservations: ResourceQuantity,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct TaskStatus {
    pub state: String,
}

// ==========================================
// 7. Secret & Config Inspect Schemas
// ==========================================

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct SecretInspect {
    #[serde(rename = "ID")]
    pub id: String,
    pub version: ObjectVersion,
    pub created_at: String,
    pub updated_at: String,
    pub spec: SecretSpec,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct SecretSpec {
    pub name: String,
    pub labels: HashMap<String, String>,
}

#[serde_with::apply(_ => #[serde(default, deserialize_with = "deserialize_null_default")])]
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ConfigInspect {
    #[serde(rename = "ID")]
    pub id: String,
    pub version: ObjectVersion,
    pub created_at: String,
    pub updated_at: String,
    pub spec: SecretSpec,
}
