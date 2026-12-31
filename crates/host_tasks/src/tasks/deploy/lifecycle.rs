//! Starting, stopping and restarting what takes more than one command, in one task.

use agent_proto_macros::host_service;

use crate::prelude::*;
use crate::services::deploy::lifecycle::run;
use crate::tasks::deploy::compose::ComposeFiles;

#[host_service]
impl Deploy {
    #[task(ServiceLifecycle)]
    async fn service_lifecycle(target: LifecycleTarget) -> Result<LifecycleReport, String> {
        run(target).await
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LifecycleTarget {
    /// Starts or restarts a compose project, recreating it when its network is gone.
    Compose {
        files: ComposeFiles,
        action: ComposeAction,
        /// How long recreating it may take.
        recreate_secs: u32,
    },
    /// Restarts every service of a stack in place.
    RestartStack { stack: String },
    /// Sets the task count of a deployed Swarm service's app, zero to stop it.
    Scale { stack: String, replicas: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposeAction {
    Start,
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleReport {
    Done,
    /// Done, by recreating the containers on the current network.
    Recreated,
    /// The stack has no such service, so nothing was changed.
    NotDeployed,
}
