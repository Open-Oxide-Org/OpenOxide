//! Docker Swarm "advanced options" for one service: the 13 Dokploy sections as a single
//! serde struct, validated in one place. Field names mirror Docker's service-spec JSON
//! (PascalCase) so the UI forms and Engine-API patches map 1:1.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::services::swarm::{NodeState, SwarmNode};

pub const NANOS_PER_SECOND: u64 = 1_000_000_000;
pub const MAX_STOP_GRACE_NS: u64 = 3_600 * NANOS_PER_SECOND;
pub const MAX_REPLICAS: u64 = 1000;
/// A database's replicas would all open the same data directory.
pub const MAX_DATABASE_REPLICAS: u64 = 1;
pub const DATABASE_REPLICAS: &str =
    "A database keeps its files in one data directory, so it runs at most 1 replica. More would corrupt the data.";
pub const MIN_MEMORY_BYTES: u64 = 6 * 1024 * 1024;
pub const SWARM_NETWORK: &str = "openoxide-swarm";
pub const RESERVED_LABEL_PREFIXES: [&str; 2] = ["openoxide.", "com.docker."];
pub const FAILURE_ACTIONS: [&str; 3] = ["pause", "continue", "rollback"];
pub const UPDATE_ORDERS: [&str; 2] = ["stop-first", "start-first"];
pub const RESTART_CONDITIONS: [&str; 3] = ["none", "on-failure", "any"];
pub const ENDPOINT_MODES: [&str; 2] = ["vip", "dnsrr"];
pub const PORT_PROTOCOLS: [&str; 3] = ["tcp", "udp", "sctp"];
pub const PUBLISH_MODES: [&str; 2] = ["ingress", "host"];
pub const HEALTHCHECK_INSTRUCTIONS: [&str; 3] = ["CMD", "CMD-SHELL", "NONE"];
pub const SPREAD_PREFIXES: [&str; 4] = ["node.labels.", "node.role", "engine.labels.", "node.id"];
pub const LOG_DRIVER_NAMES: [&str; 10] = [
    "json-file",
    "local",
    "journald",
    "syslog",
    "none",
    "gelf",
    "fluentd",
    "loki",
    "awslogs",
    "splunk",
];
pub const ULIMIT_NAMES: [&str; 16] = [
    "core",
    "cpu",
    "data",
    "fsize",
    "locks",
    "memlock",
    "msgqueue",
    "nice",
    "nofile",
    "nproc",
    "rss",
    "rtprio",
    "rttime",
    "sigpending",
    "stack",
    "as",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError {
    pub field: String,
    pub message: String,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

/// Facts about the owning service that change which settings are legal.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub is_database: bool,
    /// Host ports the panel itself needs (Traefik 80/443 are always reserved).
    pub reserved_ports: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwarmSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ModeSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_config: Option<UpdateConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_config: Option<UpdateConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_policy: Option<RestartPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub healthcheck: Option<Healthcheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub networks: Option<Vec<NetworkAttachment>>,
    /// Nanoseconds, like Docker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_grace_period: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_spec: Option<EndpointSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_driver: Option<LogDriver>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ulimits: Option<Vec<Ulimit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Resources>,
    /// Node hostname chosen at first deploy; keeps data-bearing services where their volumes are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_node: Option<String>,
    /// That node's cluster id, which unlike `pinned_node` is never shared by two nodes. Absent on
    /// pins saved before it was recorded, and meaningless without `pinned_node`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_node_id: Option<String>,
    /// The panel server registered as that node, which keeps its identity when it joins again
    /// under a new node id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_server_id: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub detach_default_network: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Exactly one field must be set (Dokploy's `modeSwarm` shape).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct ModeSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicated: Option<Replicated>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global: Option<Empty>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicated_job: Option<ReplicatedJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_job: Option<Empty>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Replicated {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replicas: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct ReplicatedJob {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_completions: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeKind {
    Replicated,
    Global,
    ReplicatedJob,
    GlobalJob,
}

impl ModeKind {
    pub fn is_job(self) -> bool {
        matches!(self, Self::ReplicatedJob | Self::GlobalJob)
    }
}

impl ModeSettings {
    pub fn replicated(replicas: u64) -> Self {
        Self {
            replicated: Some(Replicated {
                replicas: Some(replicas),
            }),
            ..Self::default()
        }
    }

    pub fn global() -> Self {
        Self {
            global: Some(Empty {}),
            ..Self::default()
        }
    }

    /// `None` when zero or several variants are set.
    pub fn kind(&self) -> Option<ModeKind> {
        let set = [
            (self.replicated.is_some(), ModeKind::Replicated),
            (self.global.is_some(), ModeKind::Global),
            (self.replicated_job.is_some(), ModeKind::ReplicatedJob),
            (self.global_job.is_some(), ModeKind::GlobalJob),
        ];
        let mut kinds = set.iter().filter(|(on, _)| *on).map(|(_, kind)| *kind);
        match (kinds.next(), kinds.next()) {
            (Some(kind), None) => Some(kind),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Placement {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preferences: Vec<Preference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_replicas: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<Platform>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Preference {
    pub spread: Spread,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Spread {
    pub spread_descriptor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Platform {
    pub architecture: String,
    #[serde(rename = "OS")]
    pub os: String,
}

/// Used for both `update_config` and `rollback_config`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct UpdateConfig {
    /// 0 = all at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallelism: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_failure_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateOrder {
    StartFirst,
    StopFirst,
}

impl UpdateOrder {
    /// Two tasks must not have the same local data open, so the old one stops first.
    pub fn default_for(keeps_local_data: bool) -> Self {
        if keeps_local_data {
            Self::StopFirst
        } else {
            Self::StartFirst
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::StartFirst => "start-first",
            Self::StopFirst => "stop-first",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct RestartPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_attempts: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Healthcheck {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub test: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_period: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retries: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct NetworkAttachment {
    pub target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub driver_opts: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct EndpointSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ports: Vec<EndpointPort>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct EndpointPort {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    pub target_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_mode: Option<String>,
}

impl EndpointPort {
    pub fn protocol(&self) -> &str {
        self.protocol.as_deref().unwrap_or("tcp")
    }

    pub fn publish_mode(&self) -> &str {
        self.publish_mode.as_deref().unwrap_or("ingress")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct LogDriver {
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Ulimit {
    pub name: String,
    pub soft: i64,
    pub hard: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Resources {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<ResourceSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservations: Option<ResourceSpec>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct ResourceSpec {
    #[serde(default, rename = "NanoCPUs", skip_serializing_if = "Option::is_none")]
    pub nano_cpus: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_bytes: Option<u64>,
}

impl SwarmSettings {
    pub fn from_json(raw: &str) -> Result<Self, String> {
        serde_json::from_str(raw).map_err(|error| error.to_string())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    pub fn mode_kind(&self) -> ModeKind {
        self.mode
            .as_ref()
            .and_then(ModeSettings::kind)
            .unwrap_or(ModeKind::Replicated)
    }

    /// Takes the replica count out of the mode. `services.replicas` is where the count lives, so
    /// settings are stored without one.
    pub fn take_replicas(&mut self) -> Option<u64> {
        self.mode.as_mut()?.replicated.as_mut()?.replicas.take()
    }

    /// Replicas for `replicated` mode; global modes ignore the count.
    pub fn effective_replicas(&self, service_replicas: u64) -> Option<u64> {
        match self.mode_kind() {
            ModeKind::Replicated => Some(
                self.mode
                    .as_ref()
                    .and_then(|mode| mode.replicated.as_ref())
                    .and_then(|replicated| replicated.replicas)
                    .unwrap_or(service_replicas),
            ),
            _ => None,
        }
    }

    /// Every problem at once, so forms can show per-field errors.
    pub fn validate(&self, context: &Context) -> Result<(), Vec<SettingsError>> {
        let mut errors = Vec::new();
        let mut fail = |field: &str, message: String| {
            errors.push(SettingsError {
                field: field.into(),
                message,
            })
        };

        self.validate_mode(context, &mut fail);
        if let Some(placement) = &self.placement {
            validate_placement(placement, &mut fail);
        }
        if let Some(config) = &self.update_config {
            validate_update_config("update_config", config, &mut fail);
        }
        if let Some(config) = &self.rollback_config {
            validate_update_config("rollback_config", config, &mut fail);
        }
        if let Some(policy) = &self.restart_policy {
            self.validate_restart(policy, &mut fail);
        }
        if let Some(check) = &self.healthcheck {
            validate_healthcheck(check, &mut fail);
        }
        if let Some(labels) = &self.labels {
            validate_labels(labels, &mut fail);
        }
        if let Some(networks) = &self.networks {
            validate_networks(networks, &mut fail);
        }
        if let Some(grace) = self.stop_grace_period
            && grace > MAX_STOP_GRACE_NS
        {
            fail("stop_grace_period", "must be between 0 and 1h".into());
        }
        if let Some(spec) = &self.endpoint_spec {
            self.validate_endpoint(spec, context, &mut fail);
        }
        if let Some(driver) = &self.log_driver {
            validate_log_driver(driver, &mut fail);
        }
        if let Some(ulimits) = &self.ulimits {
            validate_ulimits(ulimits, &mut fail);
        }
        if let Some(resources) = &self.resources {
            validate_resources(resources, &mut fail);
        }
        if let Some(node) = &self.pinned_node
            && !is_token(node)
        {
            fail("pinned_node", "must be a plain node hostname".into());
        }
        if let Some(id) = &self.pinned_node_id
            && !is_token(id)
        {
            fail("pinned_node_id", "must be a plain node id".into());
        }

        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    /// The recorded id of the node holding the data.
    pub fn data_node_id(&self) -> Option<&str> {
        self.pinned_node.as_ref()?;
        self.pinned_node_id.as_deref()
    }

    /// Whether the data pin names this node: by id when one is recorded, else by hostname.
    pub fn pins(&self, node_id: &str, hostname: &str) -> bool {
        match (self.data_node_id(), self.pinned_node.as_deref()) {
            (Some(id), _) => id == node_id,
            (None, Some(name)) => name.eq_ignore_ascii_case(hostname),
            (None, None) => false,
        }
    }

    /// The node the data pin means among the cluster's `nodes`. `server_node` is the node the
    /// pinned server is on now, which identifies it after it joined again. `None` when no single
    /// node can be told apart, so nothing is guessed.
    pub fn pinned_in<'a>(&self, nodes: &'a [SwarmNode], server_node: Option<&str>) -> Option<&'a SwarmNode> {
        let name = self.pinned_node.as_deref()?;
        let named = |node: &&SwarmNode| node.hostname.eq_ignore_ascii_case(name);
        let rejoined = || {
            nodes
                .iter()
                .filter(named)
                .find(|node| node.status != NodeState::Down && Some(node.id.as_str()) == server_node)
        };
        let only = || {
            let mut matches = nodes.iter().filter(named);
            matches.next().filter(|_| matches.next().is_none())
        };
        let Some(id) = self.pinned_node_id.as_deref() else {
            return only();
        };
        match nodes.iter().find(|node| node.id == id) {
            // Docker keeps the old entry of a node that joined again, as down.
            Some(node) if node.status == NodeState::Down => rejoined().or(Some(node)),
            Some(node) => Some(node),
            None if self.pinned_server_id.is_some() => rejoined(),
            None => only(),
        }
    }

    fn validate_mode(&self, context: &Context, fail: &mut impl FnMut(&str, String)) {
        let Some(mode) = &self.mode else { return };
        let Some(kind) = mode.kind() else {
            fail(
                "mode",
                "set exactly one of Replicated, Global, ReplicatedJob, GlobalJob".into(),
            );
            return;
        };
        if let Some(replicas) = mode.replicated.as_ref().and_then(|replicated| replicated.replicas)
            && replicas > MAX_REPLICAS
        {
            fail(
                "mode.Replicated.Replicas",
                format!("must be between 0 and {MAX_REPLICAS}"),
            );
        }
        if context.is_database
            && mode
                .replicated
                .as_ref()
                .and_then(|replicated| replicated.replicas)
                .is_some_and(|replicas| replicas > MAX_DATABASE_REPLICAS)
        {
            fail("mode.Replicated.Replicas", DATABASE_REPLICAS.into());
        }
        if let Some(job) = &mode.replicated_job {
            for (name, value) in [
                ("MaxConcurrent", job.max_concurrent),
                ("TotalCompletions", job.total_completions),
            ] {
                if let Some(value) = value
                    && !(1..=MAX_REPLICAS).contains(&value)
                {
                    fail(
                        &format!("mode.ReplicatedJob.{name}"),
                        format!("must be between 1 and {MAX_REPLICAS}"),
                    );
                }
            }
        }
        if context.is_database && (kind == ModeKind::Global || kind.is_job()) {
            fail("mode", "databases must run in replicated mode".into());
        }
        if kind.is_job() {
            if self.endpoint_spec.as_ref().is_some_and(|spec| !spec.ports.is_empty()) {
                fail("endpoint_spec.Ports", "job modes cannot publish ports".into());
            }
            if self
                .restart_policy
                .as_ref()
                .and_then(|policy| policy.condition.as_deref())
                .is_some_and(|c| c != "none")
            {
                fail(
                    "restart_policy.Condition",
                    "job modes must use restart condition none".into(),
                );
            }
        }
    }

    fn validate_restart(&self, policy: &RestartPolicy, fail: &mut impl FnMut(&str, String)) {
        if let Some(condition) = &policy.condition
            && !RESTART_CONDITIONS.contains(&condition.as_str())
        {
            fail("restart_policy.Condition", "must be none, on-failure or any".into());
        }
        if policy.max_attempts.is_some() && policy.condition.as_deref() != Some("on-failure") {
            fail(
                "restart_policy.MaxAttempts",
                "only applies with condition on-failure".into(),
            );
        }
    }

    fn validate_endpoint(&self, spec: &EndpointSpec, context: &Context, fail: &mut impl FnMut(&str, String)) {
        if let Some(mode) = &spec.mode
            && !ENDPOINT_MODES.contains(&mode.as_str())
        {
            fail("endpoint_spec.Mode", "must be vip or dnsrr".into());
        }
        let dnsrr = spec.mode.as_deref() == Some("dnsrr");
        let mut seen = Vec::new();
        for (index, port) in spec.ports.iter().enumerate() {
            let field = |name: &str| format!("endpoint_spec.Ports[{index}].{name}");
            if !PORT_PROTOCOLS.contains(&port.protocol()) {
                fail(&field("Protocol"), "must be tcp, udp or sctp".into());
            }
            if !PUBLISH_MODES.contains(&port.publish_mode()) {
                fail(&field("PublishMode"), "must be ingress or host".into());
            }
            if port.target_port == 0 {
                fail(&field("TargetPort"), "must be between 1 and 65535".into());
            }
            if port.published_port == Some(0) {
                fail(&field("PublishedPort"), "must be between 1 and 65535".into());
            }
            if let Some(published) = port.published_port {
                if [80, 443].contains(&published) || context.reserved_ports.contains(&published) {
                    fail(&field("PublishedPort"), format!("{published} is reserved by the panel"));
                }
                let key = (published, port.protocol().to_owned());
                if seen.contains(&key) {
                    fail(
                        &field("PublishedPort"),
                        format!("{published}/{} is published twice", key.1),
                    );
                }
                seen.push(key);
            }
            if dnsrr && port.publish_mode() == "ingress" {
                fail(
                    &field("PublishMode"),
                    "dnsrr cannot be combined with ingress-published ports".into(),
                );
            }
        }
    }
}

fn validate_placement(placement: &Placement, fail: &mut impl FnMut(&str, String)) {
    for (index, constraint) in placement.constraints.iter().enumerate() {
        if !valid_constraint(constraint) {
            fail(
                &format!("placement.Constraints[{index}]"),
                format!("`{constraint}` must look like node.role==worker or node.labels.key!=value"),
            );
        }
    }
    for (index, preference) in placement.preferences.iter().enumerate() {
        let descriptor = &preference.spread.spread_descriptor;
        let allowed = SPREAD_PREFIXES.iter().any(|prefix| descriptor.starts_with(prefix));
        if !allowed
            || !descriptor
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            fail(
                &format!("placement.Preferences[{index}].Spread.SpreadDescriptor"),
                "must start with node.labels., node.role, engine.labels. or node.id".into(),
            );
        }
    }
    if placement.max_replicas == Some(0) {
        fail("placement.MaxReplicas", "must be at least 1".into());
    }
    for (index, platform) in placement.platforms.iter().enumerate() {
        for (name, value) in [("Architecture", &platform.architecture), ("OS", &platform.os)] {
            if value.is_empty() || !value.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
                fail(
                    &format!("placement.Platforms[{index}].{name}"),
                    "must be a plain identifier".into(),
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstraintOperator {
    Equals,
    NotEquals,
}

impl ConstraintOperator {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Equals => "==",
            Self::NotEquals => "!=",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstraintKey {
    NodeId,
    NodeHostname,
    NodeRole,
    PlatformOs,
    PlatformArch,
    /// Node and engine labels, and anything else Docker may accept.
    Other(String),
}

impl ConstraintKey {
    pub fn as_str(&self) -> &str {
        match self {
            Self::NodeId => "node.id",
            Self::NodeHostname => "node.hostname",
            Self::NodeRole => "node.role",
            Self::PlatformOs => "node.platform.os",
            Self::PlatformArch => "node.platform.arch",
            Self::Other(key) => key,
        }
    }

    fn parse(key: &str) -> Self {
        [
            Self::NodeId,
            Self::NodeHostname,
            Self::NodeRole,
            Self::PlatformOs,
            Self::PlatformArch,
        ]
        .into_iter()
        .find(|known| known.as_str() == key)
        .unwrap_or_else(|| Self::Other(key.to_owned()))
    }
}

/// One placement constraint; displays in the spelling written to the stack file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Constraint {
    pub key: ConstraintKey,
    pub operator: ConstraintOperator,
    pub value: String,
}

impl Constraint {
    pub fn equals(key: ConstraintKey, value: impl Into<String>) -> Self {
        Self {
            key,
            operator: ConstraintOperator::Equals,
            value: value.into(),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (position, operator) = [ConstraintOperator::Equals, ConstraintOperator::NotEquals]
            .into_iter()
            .filter_map(|operator| text.find(operator.as_str()).map(|position| (position, operator)))
            .min_by_key(|(position, _)| *position)?;
        Some(Self {
            key: ConstraintKey::parse(text[..position].trim()),
            operator,
            value: text[position + 2..].trim().to_owned(),
        })
    }

    /// Whether this narrows which node runs the task. A platform does not: it says what the node
    /// must be, so data still has to be pinned somewhere.
    pub fn chooses_node(&self) -> bool {
        !matches!(self.key, ConstraintKey::PlatformOs | ConstraintKey::PlatformArch)
    }

    /// Whether no task can satisfy both this and `key == value`. Swarm compares ignoring case.
    pub fn contradicts(&self, key: &ConstraintKey, value: &str) -> bool {
        self.key == *key && (self.operator == ConstraintOperator::Equals) != self.value.eq_ignore_ascii_case(value)
    }
}

impl fmt::Display for Constraint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}", self.key.as_str(), self.operator.as_str(), self.value)
    }
}

/// The node the user chose to run a service on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetNode {
    /// The cluster's node id; unlike a hostname it is never shared by two nodes.
    pub id: String,
    /// Used to read the user's `node.hostname` constraints and the saved data pin.
    pub hostname: Option<String>,
}

impl TargetNode {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            hostname: None,
        }
    }

    pub fn hostname(mut self, hostname: impl Into<String>) -> Self {
        self.hostname = Some(hostname.into());
        self
    }

    pub fn constraint(&self) -> Constraint {
        Constraint::equals(ConstraintKey::NodeId, &self.id)
    }

    pub fn contradicted_by(&self, constraint: &Constraint) -> bool {
        constraint.contradicts(&ConstraintKey::NodeId, &self.id)
            || self
                .hostname
                .as_deref()
                .is_some_and(|hostname| constraint.contradicts(&ConstraintKey::NodeHostname, hostname))
    }
}

/// `^(node|engine)\.[A-Za-z0-9_.\-]+\s*(==|!=)\s*\S+$` without shell metacharacters.
pub fn valid_constraint(constraint: &str) -> bool {
    let Some(position) = constraint.find("==").or_else(|| constraint.find("!=")) else {
        return false;
    };
    let (key, value) = (constraint[..position].trim(), constraint[position + 2..].trim());
    let key_ok = (key.starts_with("node.") || key.starts_with("engine."))
        && key.split_once('.').is_some_and(|(_, rest)| !rest.is_empty())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    let value_ok = !value.is_empty()
        && !value.contains(char::is_whitespace)
        && !value.contains(['=', '!'])
        && !value
            .chars()
            .any(|c| ";|&$`<>()'\"\\{}*?~#".contains(c) || c.is_control());
    key_ok && value_ok
}

fn validate_update_config(section: &str, config: &UpdateConfig, fail: &mut impl FnMut(&str, String)) {
    if let Some(action) = &config.failure_action
        && !FAILURE_ACTIONS.contains(&action.as_str())
    {
        fail(
            &format!("{section}.FailureAction"),
            "must be pause, continue or rollback".into(),
        );
    }
    if let Some(order) = &config.order
        && !UPDATE_ORDERS.contains(&order.as_str())
    {
        fail(&format!("{section}.Order"), "must be stop-first or start-first".into());
    }
    if let Some(ratio) = config.max_failure_ratio
        && !(0.0..=1.0).contains(&ratio)
    {
        fail(&format!("{section}.MaxFailureRatio"), "must be between 0 and 1".into());
    }
}

fn validate_healthcheck(check: &Healthcheck, fail: &mut impl FnMut(&str, String)) {
    if let Some(instruction) = check.test.first() {
        let rest_blank = check.test[1..].iter().all(|part| part.trim().is_empty());
        if !HEALTHCHECK_INSTRUCTIONS.contains(&instruction.as_str()) {
            fail("healthcheck.Test", "must begin with CMD, CMD-SHELL or NONE".into());
        } else if instruction == "NONE" && !rest_blank {
            fail("healthcheck.Test", "NONE cannot be combined with a command".into());
        } else if instruction != "NONE" && rest_blank {
            fail(
                "healthcheck.Test",
                format!("{instruction} health checks require a command"),
            );
        } else if instruction == "CMD-SHELL" && check.test.len() > 2 {
            fail("healthcheck.Test", "CMD-SHELL takes a single command string".into());
        }
    }
    for (name, value) in [
        ("Interval", check.interval),
        ("Timeout", check.timeout),
        ("StartPeriod", check.start_period),
    ] {
        if let Some(value) = value
            && value != 0
            && value < NANOS_PER_SECOND
        {
            fail(
                &format!("healthcheck.{name}"),
                "must be 0 (inherit) or at least 1s".into(),
            );
        }
    }
}

fn validate_labels(labels: &BTreeMap<String, String>, fail: &mut impl FnMut(&str, String)) {
    for key in labels.keys() {
        if key.is_empty() || key.chars().any(|c| c.is_whitespace() || c.is_control() || c == '=') {
            fail("labels", format!("`{key}` is not a valid label key"));
        } else if let Some(prefix) = RESERVED_LABEL_PREFIXES.iter().find(|prefix| key.starts_with(**prefix)) {
            fail("labels", format!("`{key}` uses the reserved prefix {prefix}"));
        }
    }
}

fn validate_networks(networks: &[NetworkAttachment], fail: &mut impl FnMut(&str, String)) {
    let mut seen = Vec::new();
    for (index, network) in networks.iter().enumerate() {
        let field = |name: &str| format!("networks[{index}].{name}");
        if !is_token(&network.target) {
            fail(&field("Target"), "must be a valid network name".into());
        } else if network.target == SWARM_NETWORK {
            fail(&field("Target"), format!("{SWARM_NETWORK} is attached automatically"));
        } else if seen.contains(&&network.target) {
            fail(&field("Target"), format!("`{}` is attached twice", network.target));
        }
        seen.push(&network.target);
        if network.aliases.iter().any(|alias| !is_token(alias)) {
            fail(&field("Aliases"), "aliases must be plain hostnames".into());
        }
        if network
            .driver_opts
            .keys()
            .any(|key| key.is_empty() || key.chars().any(char::is_whitespace))
        {
            fail(
                &field("DriverOpts"),
                "option keys must be non-empty without whitespace".into(),
            );
        }
    }
}

fn validate_log_driver(driver: &LogDriver, fail: &mut impl FnMut(&str, String)) {
    if !LOG_DRIVER_NAMES.contains(&driver.name.as_str()) {
        fail(
            "log_driver.Name",
            format!("must be one of {}", LOG_DRIVER_NAMES.join(", ")),
        );
    }
    for key in driver.options.keys() {
        if key.is_empty()
            || !key
                .chars()
                .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '_' | '.'))
        {
            fail("log_driver.Options", format!("`{key}` must match [a-z0-9-_.]"));
        }
    }
}

fn validate_ulimits(ulimits: &[Ulimit], fail: &mut impl FnMut(&str, String)) {
    let mut seen = Vec::new();
    for (index, ulimit) in ulimits.iter().enumerate() {
        let field = |name: &str| format!("ulimits[{index}].{name}");
        if !ULIMIT_NAMES.contains(&ulimit.name.as_str()) {
            fail(&field("Name"), format!("unknown ulimit `{}`", ulimit.name));
        } else if seen.contains(&&ulimit.name) {
            fail(&field("Name"), format!("`{}` is set twice", ulimit.name));
        }
        seen.push(&ulimit.name);
        // -1 means unlimited, so it is the largest value.
        let rank = |value: i64| if value == -1 { i128::MAX } else { i128::from(value) };
        if ulimit.soft < -1 || ulimit.hard < -1 {
            fail(&field("Soft"), "limits must be -1 (unlimited) or non-negative".into());
        } else if rank(ulimit.soft) > rank(ulimit.hard) {
            fail(&field("Soft"), "soft limit cannot exceed the hard limit".into());
        }
    }
}

fn validate_resources(resources: &Resources, fail: &mut impl FnMut(&str, String)) {
    for (section, spec) in [("limits", &resources.limits), ("reservations", &resources.reservations)] {
        let Some(spec) = spec else { continue };
        if spec.nano_cpus == Some(0) {
            fail(
                &format!("resources.{section}.NanoCPUs"),
                "must be greater than 0".into(),
            );
        }
        if let Some(memory) = spec.memory_bytes
            && memory < MIN_MEMORY_BYTES
        {
            fail(
                &format!("resources.{section}.MemoryBytes"),
                "must be at least 6MiB".into(),
            );
        }
    }
    let (Some(limits), Some(reservations)) = (&resources.limits, &resources.reservations) else {
        return;
    };
    if let (Some(limit), Some(reserved)) = (limits.nano_cpus, reservations.nano_cpus)
        && reserved > limit
    {
        fail(
            "resources.reservations.NanoCPUs",
            "reservation cannot exceed the limit".into(),
        );
    }
    if let (Some(limit), Some(reserved)) = (limits.memory_bytes, reservations.memory_bytes)
        && reserved > limit
    {
        fail(
            "resources.reservations.MemoryBytes",
            "reservation cannot exceed the limit".into(),
        );
    }
}

/// Hostname/network-name shaped identifier; also keeps values safe in YAML keys and argv.
pub fn is_token(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && value.len() <= 128
}

/// Go-style duration compose understands (`1m30s`, `500ms`).
pub fn format_duration(ns: u64) -> String {
    if ns == 0 {
        return "0s".into();
    }
    if ns.is_multiple_of(NANOS_PER_SECOND) {
        let seconds = ns / NANOS_PER_SECOND;
        let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        let mut out = String::new();
        if hours > 0 {
            out.push_str(&format!("{hours}h"));
        }
        if minutes > 0 {
            out.push_str(&format!("{minutes}m"));
        }
        if seconds > 0 {
            out.push_str(&format!("{seconds}s"));
        }
        return out;
    }
    if ns.is_multiple_of(1_000_000) {
        return format!("{}ms", ns / 1_000_000);
    }
    format!("{ns}ns")
}
