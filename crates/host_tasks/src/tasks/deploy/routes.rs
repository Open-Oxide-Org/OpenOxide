//! A service's proxy route published as one task: proxy check, network joins and the route file.

use agent_proto_macros::host_service;

use crate::prelude::*;
use crate::services::deploy::routes::publish_routes as run;
use crate::tasks::deploy::application::{NetworkOutcome, RoutePublication};
use crate::tasks::deploy::compose::ComposeFiles;

#[host_service]
impl Deploy {
    /// Connects what the domains reach to the proxy and writes their route file.
    #[task(PublishRoutes)]
    async fn publish_routes(plan: RoutePlan) -> Result<PublishRoutesReport, String> {
        run(plan).await
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoutePlan {
    /// The route file, the proxy expected to read it and the networks its upstreams join. With
    /// upstreams to resolve, `config` names each by its placeholder.
    pub publication: RoutePublication,
    pub targets: RouteTargets,
    /// The proxy's own bridge network, created when missing.
    pub bridge: Option<String>,
    /// The proxy container joining the overlay, to reach Swarm workloads.
    pub attach: Option<NetworkAttachment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetworkAttachment {
    pub network: String,
    pub container: String,
}

/// What the domains reach.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RouteTargets {
    /// The route is only being removed.
    Nothing,
    /// A container known by name, which may not exist yet.
    Container { name: String },
    /// Containers of a compose project, chosen by their service.
    Compose {
        files: ComposeFiles,
        upstreams: Vec<RouteUpstream>,
    },
    /// Services of a Swarm stack, reached by their DNS name on `overlay` when `dns`, and otherwise
    /// through a task's container on this machine.
    Stack {
        stack: String,
        overlay: String,
        dns: bool,
        upstreams: Vec<RouteUpstream>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteUpstream {
    /// Stands for the container's name in the route file.
    pub placeholder: String,
    /// `None` takes the only service.
    pub service: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PublishRoutesReport {
    Published {
        /// How joining a [`RouteTargets::Container`] went.
        networks: Vec<NetworkOutcome>,
        attach_error: Option<String>,
        /// Stack services the overlay does not reach.
        off_overlay: Vec<String>,
    },
    /// The route was not written: the panel has to do it, and say why, step by step.
    NeedsPanel { reason: String },
}
