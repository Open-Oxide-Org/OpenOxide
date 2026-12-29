//! The Swarm half of a plan, and what a finished rollout reports.

use super::super::swarm::render::RenderOverrides;
use super::super::swarm::settings::TargetNode;
use super::super::swarm::{Mount as SwarmMount, SwarmSettings, stack_name};

/// How a service runs on a Swarm instead of as one container: rendered into a stack file and
/// deployed from the cluster's manager.
#[derive(Clone, Debug)]
pub struct SwarmPlan {
    pub stack: String,
    pub stack_file: String,
    /// The Swarm service inside the stack: `{stack}_app`.
    pub service: String,
    pub settings: SwarmSettings,
    pub replicas: u64,
    pub is_database: bool,
    pub mounts: Vec<SwarmMount>,
    /// Where an image built on the manager is pushed so other nodes can pull it.
    pub push_to: Option<String>,
    /// Docker configs for file mounts: name and content, created before the stack deploys.
    pub configs: Vec<(String, String)>,
    /// The node the user chose; `None` leaves placement to the settings and the data pin.
    pub target_node: Option<TargetNode>,
    pub entrypoint: Vec<String>,
}

impl SwarmPlan {
    pub fn new(service_id: u64, settings: SwarmSettings, replicas: u64, is_database: bool) -> Self {
        let stack = stack_name(service_id as i64);
        Self {
            stack_file: crate::services::swarm::stacks::stack_file(&stack),
            service: format!("{stack}_app"),
            stack,
            settings,
            replicas,
            is_database,
            mounts: Vec::new(),
            push_to: None,
            configs: Vec::new(),
            target_node: None,
            entrypoint: Vec::new(),
        }
    }

    pub fn overrides(&self) -> RenderOverrides {
        RenderOverrides {
            target_node: self.target_node.clone(),
            entrypoint: self.entrypoint.clone(),
        }
    }
}

/// The facts of a finished Swarm rollout the panel keeps for display and rollback.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SwarmRecord {
    /// `Version.Index` of the Swarm service before the rollout updated it.
    pub service_version: u64,
    /// The last `UpdateStatus.State`, `completed` when the rollout finished cleanly.
    pub update_state: String,
    /// `sha256:...` of the image the tasks run.
    pub image_digest: Option<String>,
    /// Node hostname that data-bearing services are kept on.
    pub pinned_node: Option<String>,
    pub pinned_node_id: Option<String>,
    pub pinned_server_id: Option<u64>,
}
