//! A rendered Swarm stack released by the manager that deploys it, in one task.

use std::collections::BTreeMap;

use agent_proto_macros::host_service;

use crate::prelude::*;
use crate::services::deploy::release_swarm::release_swarm;
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::swarm::SwarmStack;

#[host_service]
impl Deploy {
    /// Deploys the stack, waits for its service to converge and clears what the old one used.
    #[task(ReleaseSwarmService)]
    async fn release_swarm_service(
        stack: SwarmStack,
        service: String,
        wait: SwarmWait,
        /// The configs and secrets the new release names.
        keep: Vec<String>,
        /// The variables of a Postgres database whose task runs on this manager.
        statistics: Option<BTreeMap<String, Secret>>,
    ) -> Result<SwarmReleaseReport, String> {
        release_swarm(stack, service, wait, keep, statistics).await
    }
}

/// How long the rollout may take and what counts as done.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwarmWait {
    pub timeout_ms: u64,
    pub replicas: u64,
    pub job: bool,
    /// Set for a replicated job only.
    pub completions: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwarmReleaseReport {
    /// The service's version before the release; zero when it is new.
    pub previous_version: u64,
    pub state: String,
    /// `repo:tag@sha256:...` as the manager resolved it.
    pub image: Option<String>,
}
