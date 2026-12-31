//! A compose project's deployment as one task: snapshot, files, `up`, restore on failure and route.

use agent_proto_macros::host_service;

use crate::prelude::*;
use crate::services::deploy::checkout::{PatchFile, SeenBlobs};
use crate::services::deploy::compose_application::deploy_compose as run;
use crate::services::deploy::release::ComposeRelease;
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::registry::RegistrySignIn;
use crate::tasks::deploy::routes::{PublishRoutesReport, RoutePlan};

#[host_service]
impl Deploy {
    /// Puts a release in place with `docker compose up` and brings the previous one back if it does
    /// not come up.
    #[task(DeployCompose)]
    async fn deploy_compose(
        registry: Option<RegistrySignIn>,
        release: ComposeRelease,
        project: String,
        previous_patches: PreviousPatches,
        custom: Vec<String>,
        pull: bool,
        ready_cap_secs: u32,
        routes: Option<RoutePlan>,
    ) -> Result<DeployComposeReport, String> {
        run(
            registry,
            release,
            project,
            previous_patches,
            custom,
            pull,
            ready_cap_secs,
            routes,
        )
        .await
    }
}

/// How a checkout gets back what the running version was patched with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PreviousPatches {
    /// Patched files to remove before the commit is checked out.
    pub clear: Vec<String>,
    pub reapply: Vec<PatchFile>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeployComposeReport {
    pub seen: SeenBlobs,
    pub commit_sha: Option<String>,
    /// `None` when routing was not part of the task. `Err` leaves the release running.
    pub routes: Option<Result<PublishRoutesReport, String>>,
}

/// What a compose project was doing before a release.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ComposePrevious {
    Healthy {
        snapshot: ComposeSnapshot,
    },
    /// No container existed, so whatever the release starts may be removed again.
    Nothing,
    /// Something was there that cannot be put back.
    Unknown,
}

/// The files and source of the version that was up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComposeSnapshot {
    pub env: Secret,
    /// Other files to write back, by full path.
    pub files: Vec<(String, Secret)>,
    pub source: SnapshotSource,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum SnapshotSource {
    Yaml { yaml: Secret },
    Commit { commit: String },
}

/// How far a compose release got, for a panel that has to undo one cut off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum ComposeStage {
    /// Sent before anything is written. It holds the service's variables, so it must not be logged.
    Previous { previous: ComposePrevious },
    /// Containers may change from here on.
    Starting,
    /// Nothing is left to undo.
    Settled,
}
