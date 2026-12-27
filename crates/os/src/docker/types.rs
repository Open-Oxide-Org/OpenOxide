use crate::docker::parse_docker_size;
use serde::{Deserialize, Serialize};
use std::fmt;

fn deserialize_null_default<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Null => Ok(String::new()),
        serde_json::Value::String(value) => Ok(value),
        serde_json::Value::Array(values) => Ok(values
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect::<Vec<_>>()
            .join(",")),
        value => Ok(value.to_string()),
    }
}

macro_rules! docker_row {
    ($name:ident { $($field:ident : $rename:literal),* $(,)? }) => {
        #[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
        pub struct $name { $(#[serde(rename = $rename, default, deserialize_with = "deserialize_null_default")] pub $field: String,)* }
    };
}

docker_row!(ContainerSummary {
    id: "ID",
    image: "Image",
    command: "Command",
    created_at: "CreatedAt",
    running_for: "RunningFor",
    ports: "Ports",
    status: "Status",
    size: "Size",
    names: "Names",
    labels: "Labels",
    mounts: "Mounts",
    networks: "Networks",
    state: "State"
});
docker_row!(ContainerStats {
    id: "ID",
    container: "Container",
    name: "Name",
    cpu_perc: "CPUPerc",
    mem_usage: "MemUsage",
    mem_perc: "MemPerc",
    net_io: "NetIO",
    block_io: "BlockIO",
    pids: "PIDs"
});

/// Docker prints `--` for a value it has no reading of.
impl ContainerStats {
    /// Percent of one CPU, so a busy multi-core container exceeds 100.
    pub fn cpu_percent(&self) -> Option<f64> {
        self.cpu_perc.trim().strip_suffix('%')?.parse().ok()
    }

    pub fn memory_used_bytes(&self) -> Option<u64> {
        parse_docker_size(self.mem_usage.split_once('/')?.0)
    }

    pub fn memory_limit_bytes(&self) -> Option<u64> {
        parse_docker_size(self.mem_usage.split_once('/')?.1)
    }
}

docker_row!(BuildCacheSummary {
    id: "ID",
    cache_type: "CacheType",
    description: "Description",
    size: "Size",
    created_since: "CreatedSince",
    last_used_since: "LastUsedSince",
    usage_count: "UsageCount",
    in_use: "InUse",
    shared: "Shared"
});
docker_row!(ImageSummary {
    id: "ID",
    repository: "Repository",
    tag: "Tag",
    digest: "Digest",
    created_at: "CreatedAt",
    created_since: "CreatedSince",
    size: "Size",
    shared_size: "SharedSize",
    unique_size: "UniqueSize",
    containers: "Containers"
});
docker_row!(NetworkSummary {
    id: "ID",
    name: "Name",
    driver: "Driver",
    scope: "Scope",
    ipv6: "IPv6",
    internal: "Internal",
    labels: "Labels",
    created_at: "CreatedAt"
});
docker_row!(VolumeSummary {
    name: "Name",
    driver: "Driver",
    scope: "Scope",
    mountpoint: "Mountpoint",
    labels: "Labels",
    availability: "Availability",
    group: "Group",
    links: "Links",
    size: "Size"
});
docker_row!(ServiceSummary {
    id: "ID",
    name: "Name",
    mode: "Mode",
    replicas: "Replicas",
    image: "Image",
    ports: "Ports"
});
docker_row!(NodeSummary {
    id: "ID",
    hostname: "Hostname",
    status: "Status",
    availability: "Availability",
    manager_status: "ManagerStatus",
    engine_version: "EngineVersion"
});
docker_row!(StackSummary {
    name: "Name",
    services: "Services",
    orchestrator: "Orchestrator",
    namespace: "Namespace"
});
docker_row!(TaskSummary {
    id: "ID",
    name: "Name",
    image: "Image",
    node: "Node",
    desired_state: "DesiredState",
    current_state: "CurrentState",
    error: "Error",
    ports: "Ports"
});
/// The state word that opens a `docker service ps` `CurrentState`, such as `Running 2 minutes ago`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskState {
    New,
    Pending,
    Assigned,
    Accepted,
    Preparing,
    Ready,
    Starting,
    Running,
    Complete,
    Shutdown,
    Failed,
    Rejected,
    Remove,
    Orphaned,
    #[default]
    Unknown,
}

impl TaskState {
    pub fn parse(current_state: &str) -> Self {
        let word = current_state.split_whitespace().next().unwrap_or_default();
        match word.to_ascii_lowercase().as_str() {
            "new" => Self::New,
            "pending" => Self::Pending,
            "assigned" => Self::Assigned,
            "accepted" => Self::Accepted,
            "preparing" => Self::Preparing,
            "ready" => Self::Ready,
            "starting" => Self::Starting,
            "running" => Self::Running,
            "complete" => Self::Complete,
            "shutdown" => Self::Shutdown,
            "failed" => Self::Failed,
            "rejected" => Self::Rejected,
            "remove" => Self::Remove,
            "orphaned" => Self::Orphaned,
            _ => Self::Unknown,
        }
    }
}

impl TaskSummary {
    pub fn state(&self) -> TaskState {
        TaskState::parse(&self.current_state)
    }

    /// A task is named `<service>.<slot>`, or `<service>.<node id>` for a global service.
    pub fn service_name(&self) -> Option<&str> {
        self.name.rsplit_once('.').map(|(service, _)| service)
    }
}

docker_row!(SecretSummary {
    id: "ID",
    name: "Name",
    driver: "Driver",
    created_at: "CreatedAt",
    updated_at: "UpdatedAt",
    labels: "Labels"
});
docker_row!(ConfigSummary {
    id: "ID",
    name: "Name",
    created_at: "CreatedAt",
    updated_at: "UpdatedAt",
    labels: "Labels"
});

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ComposeContainer {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub health: String,
    #[serde(default)]
    pub exit_code: i64,
    #[serde(default)]
    pub publishers: Vec<ComposePublisher>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ComposePublisher {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub target_port: i64,
    #[serde(default)]
    pub published_port: i64,
    #[serde(default)]
    pub protocol: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DockerVersion {
    #[serde(default)]
    pub client: DockerVersionComponent,
    #[serde(default)]
    pub server: DockerVersionComponent,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DockerVersionComponent {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub api_version: String,
    #[serde(default)]
    pub git_commit: String,
    #[serde(default)]
    pub go_version: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub arch: String,
}

pub type DockerInfo = serde_json::Map<String, serde_json::Value>;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SwarmInfo {
    #[serde(rename = "NodeID", default)]
    pub node_id: String,
    #[serde(default)]
    pub node_addr: String,
    #[serde(default)]
    pub local_node_state: String,
    #[serde(default)]
    pub control_available: bool,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub remote_managers: Option<Vec<SwarmRemoteManager>>,
    #[serde(default)]
    pub nodes: u32,
    #[serde(default)]
    pub managers: u32,
    pub cluster: Option<SwarmClusterInfo>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SwarmRemoteManager {
    #[serde(rename = "NodeID", default)]
    pub node_id: String,
    #[serde(default)]
    pub addr: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SwarmClusterInfo {
    #[serde(rename = "ID", default)]
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub data_path_port: u16,
    #[serde(default)]
    pub subnet_size: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkDriver {
    Bridge,
    Overlay,
    Macvlan,
    Ipvlan,
    Host,
    None,
    Custom(String),
}

impl NetworkDriver {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Bridge => "bridge",
            Self::Overlay => "overlay",
            Self::Macvlan => "macvlan",
            Self::Ipvlan => "ipvlan",
            Self::Host => "host",
            Self::None => "none",
            Self::Custom(s) => s.as_str(),
        }
    }
}

impl From<String> for NetworkDriver {
    fn from(s: String) -> Self {
        match s.as_str() {
            "bridge" => Self::Bridge,
            "overlay" => Self::Overlay,
            "macvlan" => Self::Macvlan,
            "ipvlan" => Self::Ipvlan,
            "host" => Self::Host,
            "none" => Self::None,
            _ => Self::Custom(s),
        }
    }
}

impl<'a> From<&'a str> for NetworkDriver {
    fn from(s: &'a str) -> Self {
        match s {
            "bridge" => Self::Bridge,
            "overlay" => Self::Overlay,
            "macvlan" => Self::Macvlan,
            "ipvlan" => Self::Ipvlan,
            "host" => Self::Host,
            "none" => Self::None,
            _ => Self::Custom(s.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeDriver {
    Local,
    Custom(String),
}

impl VolumeDriver {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Custom(s) => s.as_str(),
        }
    }
}

impl From<String> for VolumeDriver {
    fn from(s: String) -> Self {
        match s.as_str() {
            "local" => Self::Local,
            _ => Self::Custom(s),
        }
    }
}

impl<'a> From<&'a str> for VolumeDriver {
    fn from(s: &'a str) -> Self {
        match s {
            "local" => Self::Local,
            _ => Self::Custom(s.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildProgress {
    Auto,
    Plain,
    Tty,
}

impl BuildProgress {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Plain => "plain",
            Self::Tty => "tty",
        }
    }
}

impl From<String> for BuildProgress {
    fn from(s: String) -> Self {
        match s.to_lowercase().as_str() {
            "plain" => Self::Plain,
            "tty" => Self::Tty,
            _ => Self::Auto,
        }
    }
}

impl<'a> From<&'a str> for BuildProgress {
    fn from(s: &'a str) -> Self {
        match s.to_lowercase().as_str() {
            "plain" => Self::Plain,
            "tty" => Self::Tty,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkScope {
    Local,
    Swarm,
    Global,
}

impl fmt::Display for NetworkScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Local => "local",
            Self::Swarm => "swarm",
            Self::Global => "global",
        })
    }
}

impl From<String> for NetworkScope {
    fn from(s: String) -> Self {
        match s.to_lowercase().as_str() {
            "local" => Self::Local,
            "swarm" => Self::Swarm,
            "global" => Self::Global,
            _ => Self::Local,
        }
    }
}

impl<'a> From<&'a str> for NetworkScope {
    fn from(s: &'a str) -> Self {
        match s.to_lowercase().as_str() {
            "local" => Self::Local,
            "swarm" => Self::Swarm,
            "global" => Self::Global,
            _ => Self::Local,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkType {
    Custom,
    Builtin,
}

impl fmt::Display for NetworkType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Custom => "custom",
            Self::Builtin => "builtin",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RmiMode {
    All,
    Local,
}

impl RmiMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Local => "local",
        }
    }
}

impl From<String> for RmiMode {
    fn from(s: String) -> Self {
        match s.to_lowercase().as_str() {
            "all" => Self::All,
            _ => Self::Local,
        }
    }
}

impl<'a> From<&'a str> for RmiMode {
    fn from(s: &'a str) -> Self {
        match s.to_lowercase().as_str() {
            "all" => Self::All,
            _ => Self::Local,
        }
    }
}
