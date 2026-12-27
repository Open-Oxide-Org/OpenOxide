//! The overlay networks Swarm workloads use.

use super::failure;
use super::status;
use crate::services::agent::types::SWARM_INTERNAL_NETWORK;
use crate::services::agent::types::SWARM_NETWORK;
use os::docker::DockerCli;
use os::docker::NetworkDriver;
use os::docker::error::DockerObject;
use os::docker::error::is_already_exists;
use os::docker::error::is_missing;
use os::exec::ExecError;

/// Creates the two overlay networks Swarm workloads use, or verifies the ones that exist: a network
/// of that name that is not a Swarm-scoped overlay is an error, never replaced. The legacy
/// `openoxide` bridge is not touched. Outside a manager nothing changes. Resolves to what was created.
pub async fn ensure_overlay_networks(docker: &DockerCli) -> Result<Vec<&'static str>, String> {
    if !status(docker).await?.manager {
        return Ok(Vec::new());
    }
    let mut created = Vec::new();
    for (name, attachable) in [(SWARM_NETWORK, true), (SWARM_INTERNAL_NETWORK, false)] {
        if ensure_overlay(docker, name, attachable).await? {
            created.push(name);
        }
    }
    Ok(created)
}

async fn ensure_overlay(docker: &DockerCli, name: &str, attachable: bool) -> Result<bool, String> {
    let networks = docker.networks();
    match networks.inspect(name).await {
        Ok(existing) => return verify_overlay(name, &existing.driver, &existing.scope).map(|()| false),
        Err(ExecError::CommandFailed { .. }) => {}
        Err(error) if is_missing(&error, DockerObject::Network, name) => {}
        Err(error) => return Err(failure(&error)),
    }
    let create = networks.create(name).driver(NetworkDriver::Overlay);
    let create = if attachable {
        create.attachable()
    } else {
        create.opt("encrypted", "true")
    };
    match create.run().await {
        Ok(_) => Ok(true),
        // A concurrent setup created it between the inspect and the create.
        Err(error) if is_already_exists(&error) => Ok(false),
        Err(error) => Err(failure(&error)),
    }
}

pub fn verify_overlay(name: &str, driver: &str, scope: &str) -> Result<(), String> {
    if driver == "overlay" && scope == "swarm" {
        return Ok(());
    }
    Err(format!(
        "Network {name} already exists as a {scope} {driver} network, not a Swarm overlay. Remove or rename it, then try again."
    ))
}
