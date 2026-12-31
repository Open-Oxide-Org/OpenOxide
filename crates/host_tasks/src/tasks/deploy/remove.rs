//! A deleted service's part on one machine, taken off as one task.

use agent_proto_macros::host_service;

use crate::prelude::*;
use crate::services::deploy::remove::remove_service as run;

#[host_service]
impl Deploy {
    /// Stops what a service runs on this machine and clears what it left there.
    #[task(RemoveService)]
    async fn remove_service(removal: ServiceRemoval) -> Result<RemoveServiceReport, String> {
        run(removal).await
    }
}

/// What one machine holds of a service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServiceRemoval {
    /// A stack whose tasks have to exit before this machine's files go.
    pub wait_for_stack: Option<String>,
    /// A failure here fails the task, as something may still be running.
    pub workload: Option<Workload>,
    /// The repository of the images built for the service, removed with their build caches.
    pub images: Option<String>,
    /// Directories removed with everything in them.
    pub dirs: Vec<String>,
    /// A file that may not exist.
    pub optional_file: Option<String>,
    /// A directory removed only when empty, and reported when it stays.
    pub keep_dir: Option<String>,
    /// The stack whose labelled volumes are removed.
    pub stack_volumes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Workload {
    Containers {
        names: Vec<String>,
        /// Also the anonymous volumes their images declare.
        volumes: bool,
    },
    Compose {
        project: String,
        volumes: bool,
    },
    SwarmStack {
        stack: String,
        dir: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoveServiceReport {
    /// What was left behind.
    pub warnings: Vec<String>,
    /// The kept directory that still holds something.
    pub kept: Option<String>,
}
