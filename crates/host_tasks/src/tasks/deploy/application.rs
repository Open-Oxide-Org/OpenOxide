//! A standalone application's deployment as one task: source or image, container, network and route.

use agent_proto_macros::host_service;

use crate::prelude::*;
use crate::services::deploy::application::deploy_application as run;
use crate::services::deploy::checkout::SeenBlobs;
use crate::tasks::deploy::common::Secret;
use crate::tasks::deploy::container::{ContainerSpec, ImageSource};
use crate::tasks::deploy::image::{AppSource, BuildRecipe};
use crate::tasks::deploy::registry::RegistrySignIn;

#[host_service]
impl Deploy {
    /// Builds or pulls, swaps the container, and puts its domains' routes in place.
    #[task(DeployApplication)]
    async fn deploy_application(
        build: Option<ApplicationBuild>,
        registry: Option<RegistrySignIn>,
        rollout: ApplicationRollout,
        release: ReleaseProbe,
        routes: Option<RoutePublication>,
    ) -> Result<DeployApplicationReport, String> {
        run(build, registry, rollout, release, routes).await
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationBuild {
    pub source: AppSource,
    pub recipe: BuildRecipe,
    pub builder: String,
    pub notes: Vec<String>,
}

/// The container to run, as [`RolloutContainer`](crate::RolloutContainer) takes it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplicationRollout {
    pub container: ContainerSpec,
    pub source: ImageSource,
    pub proxy_network: String,
    pub ready_cap_secs: u32,
    pub restore_secs: u32,
}

/// What to read about the release once it runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseProbe {
    /// The id of the image the container runs, for a tag that can move.
    pub image_id: bool,
    /// The checkout whose commit was released.
    pub commit_dir: Option<String>,
    pub manifests: Option<ManifestRead>,
}

/// Files that name the application's runtime.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestRead {
    pub dir: String,
    pub names: Vec<String>,
    pub max_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoutePublication {
    /// Networks the container joins so that the proxy reaches it.
    pub networks: Vec<String>,
    pub dir: String,
    pub file: String,
    /// `None` removes the file. It may hold password hashes.
    pub config: Option<Secret>,
    pub proxy: Option<ProxyCheck>,
}

/// What a proxy serving the route looks like.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProxyCheck {
    pub runtime: ProxyRuntimeCheck,
    pub config_path: String,
    /// Generated configurations the panel would replace.
    pub stale_configs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "runtime", rename_all = "snake_case")]
pub enum ProxyRuntimeCheck {
    Container {
        name: String,
        mount_source: String,
        mount_target: String,
    },
    Service {
        name: String,
    },
}

/// What every phase ended with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeployApplicationReport {
    pub seen: SeenBlobs,
    /// The image reference that was rolled out.
    pub image: String,
    pub image_id: Option<String>,
    pub commit_sha: Option<String>,
    pub manifests: Vec<(String, String)>,
    pub networks: Vec<NetworkOutcome>,
    pub route: RouteOutcome,
    /// Why the proxy needs setting up before the route is served.
    pub proxy_attention: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkOutcome {
    pub network: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RouteOutcome {
    /// Routing was not part of the task.
    Unchanged,
    Written,
    Failed {
        error: String,
    },
}
