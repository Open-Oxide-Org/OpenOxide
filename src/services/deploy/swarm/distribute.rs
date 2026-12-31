//! Getting a built image to every node that may run it: push to the service's registry, read the
//! digest the registry assigned, and deploy by digest. Without a registry only one node has the
//! image, so the service is either pinned to it or refused.

pub use os::docker::core::types::digest_for;

use super::settings::{ModeKind, SwarmSettings};
use crate::services::deploy::plan::DeployPlan;
use crate::services::deploy::registry::RegistryLogin;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Distribution {
    /// The image comes from a registry already (Image, Database and rollbacks to a pushed image).
    Pulled,
    /// Built here and pushed to `target`.
    Push { target: String },
    /// Built here with nowhere to push: runs only on the build node.
    PinToBuildNode,
}

/// Whether the settings let tasks land on more than the build node.
pub fn spreads_across_nodes(settings: &SwarmSettings, replicas: u64) -> bool {
    match settings.mode_kind() {
        ModeKind::Global | ModeKind::GlobalJob => true,
        _ => settings.effective_replicas(replicas).unwrap_or(1) > 1,
    }
}

/// How a built image reaches the nodes; an error names what the user must configure. `pinned` says
/// every task runs on the build node already, where any number of replicas can share the image.
pub fn decide(
    settings: &SwarmSettings,
    replicas: u64,
    built_here: bool,
    push_to: Option<&str>,
    pinned: bool,
) -> Result<Distribution, String> {
    if !built_here {
        return Ok(Distribution::Pulled);
    }
    if let Some(target) = push_to {
        return Ok(Distribution::Push {
            target: target.to_owned(),
        });
    }
    if !pinned && spreads_across_nodes(settings, replicas) {
        return Err(
            "This service runs on more than one node but its image is built on one only. \
             Select a registry for the service so the other nodes can pull it, pin the service to its server, \
             or run a single replica."
                .into(),
        );
    }
    Ok(Distribution::PinToBuildNode)
}

/// Names the registry a built image will be pushed to.
pub fn attach_registry(plan: &mut DeployPlan, registry: &RegistryLogin) {
    if let DeployPlan::Compose(compose) = plan {
        compose.push_repo = compose.stack.then(|| registry.qualify(&compose.image_repo()));
        return;
    }
    let local = match plan {
        DeployPlan::App { container, .. } => container.image.clone(),
        _ => return,
    };
    if let Some(swarm) = plan.swarm_mut() {
        swarm.push_to = Some(registry.qualify(&local));
    }
}
