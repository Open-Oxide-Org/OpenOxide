//! Networks on a server.

use std::net::IpAddr;

use os::docker::{DockerCli, NetworkDriver as Driver, NetworkInspect};
use serde_json::Value;

use super::ownership::{ContainerLock, Facts};
use super::prune::{Guard, Listed, ensure_removable};
use super::usage::{Attachment, attachments, labelled, load_ownership, owner_by_use, users};
use super::{CHANGE_TIMEOUT, DockerFailure, DockerObjectId, IDS_PER_COMMAND, LIST_TIMEOUT, cli, containers};
use crate::http::dto::docker::{DockerItem, DockerNetwork, DockerOwner, NetworkDriver, StoreNetwork};
use crate::models::Server;
use crate::services::agent::types::{SWARM_INTERNAL_NETWORK, SWARM_NETWORK, TRAEFIK_NETWORK};
use crate::services::deploy::is_volume_name;

/// Docker's own networks.
const BUILT_IN: [&str; 5] = ["bridge", "host", "none", "ingress", "docker_gwbridge"];
/// The networks routing runs over.
const PANEL: [&str; 3] = [TRAEFIK_NETWORK, SWARM_NETWORK, SWARM_INTERNAL_NETWORK];
const BUILT_IN_REASON: &str = "Docker's own network.";
const PANEL_REASON: &str = "OpenOxide routes traffic over this network.";

async fn inspected(docker: &DockerCli) -> Result<Vec<NetworkInspect>, DockerFailure> {
    let listed = docker.networks().list().no_trunc().list().await?;
    let ids: Vec<String> = listed.into_iter().map(|network| network.id).collect();
    let mut networks = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(IDS_PER_COMMAND) {
        let batch = docker
            .networks()
            .inspect_cmd(chunk[0].as_str())
            .networks(chunk[1..].iter().map(String::as_str))
            .list()
            .await?;
        networks.extend(batch);
    }
    Ok(networks)
}

fn subnets(network: &NetworkInspect) -> Vec<String> {
    network
        .ipam
        .get("Config")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|config| config.get("Subnet")?.as_str().map(str::to_string))
        .collect()
}

pub(super) async fn read(server: &Server, docker: &DockerCli) -> Result<Vec<Listed<DockerNetwork>>, DockerFailure> {
    // A network can be removed between listing it and reading it.
    let networks = match inspected(docker).await {
        Err(DockerFailure::NotFound) => inspected(docker).await,
        result => result,
    }?;
    let attachments = attachments(docker).await?;
    let mut facts: Vec<Facts> = attachments.iter().map(|attachment| attachment.facts.clone()).collect();
    facts.extend(networks.iter().map(|network| labelled(&network.name, &network.labels)));
    let ownership = load_ownership(server, &facts).await?;

    Ok(networks
        .into_iter()
        .map(|network| {
            let name = network.name.as_str();
            let guard = if BUILT_IN.contains(&name) {
                Some(Guard::Protected(BUILT_IN_REASON))
            } else {
                PANEL.contains(&name).then_some(Guard::Protected(PANEL_REASON))
            };
            let holds = |attachment: &Attachment| attachment.joins_network(&network.id, name);
            // Containers of every owner share these, so their users say nothing about whose they are.
            let owner = match &guard {
                Some(_) if PANEL.contains(&name) => DockerOwner::System,
                Some(_) => DockerOwner::External,
                None => owner_by_use(&ownership, &attachments, holds, &labelled(name, &network.labels)),
            };
            Listed {
                view: DockerNetwork {
                    item: DockerItem {
                        used_by: users(&attachments, holds),
                        locked: guard.as_ref().map(|guard| guard.reason().to_string()),
                        owner,
                        id: network.id.clone(),
                        name: network.name.clone(),
                    },
                    subnets: subnets(&network),
                    driver: network.driver,
                    scope: network.scope,
                },
                guard,
            }
        })
        .collect())
}

pub async fn list(server: &Server) -> Result<Vec<DockerNetwork>, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    Ok(read(server, &docker)
        .await?
        .into_iter()
        .map(|listed| listed.view)
        .collect())
}

pub async fn inspect(server: &Server, id: &DockerObjectId) -> Result<Value, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    Ok(docker.networks().inspect_raw(id.as_str()).await?)
}

pub async fn create(server: &Server, network: &StoreNetwork) -> Result<(), DockerFailure> {
    // Docker names networks by the same rule as volumes.
    if !is_volume_name(&network.name) {
        return Err(DockerFailure::InvalidId);
    }
    if BUILT_IN.contains(&network.name.as_str()) || PANEL.contains(&network.name.as_str()) {
        return Err(DockerFailure::Protected(
            "That name belongs to Docker or OpenOxide.".into(),
        ));
    }
    let subnet = network.subnet.as_deref().filter(|text| !text.is_empty());
    let gateway = network.gateway.as_deref().filter(|text| !text.is_empty());
    if subnet.is_some_and(|subnet| !is_subnet(subnet)) {
        return Err(DockerFailure::Invalid(
            "Give the subnet as an address and prefix, such as 10.5.0.0/24.".into(),
        ));
    }
    if gateway.is_some_and(|gateway| gateway.parse::<IpAddr>().is_err()) {
        return Err(DockerFailure::Invalid("The gateway must be an IP address.".into()));
    }

    let docker = cli(server, CHANGE_TIMEOUT)?;
    let networks = docker.networks();
    let mut create = networks.create(network.name.as_str()).driver(match network.driver {
        NetworkDriver::Bridge => Driver::Bridge,
        NetworkDriver::Overlay => Driver::Overlay,
    });
    if let Some(subnet) = subnet {
        create = create.subnet(subnet);
    }
    if let Some(gateway) = gateway {
        create = create.gateway(gateway);
    }
    if network.internal {
        create = create.internal();
    }
    if network.attachable {
        create = create.attachable();
    }
    create.run().await?;
    Ok(())
}

fn is_subnet(text: &str) -> bool {
    text.split_once('/').is_some_and(|(address, prefix)| {
        let longest = match address.parse::<IpAddr>() {
            Ok(IpAddr::V4(_)) => 32,
            Ok(IpAddr::V6(_)) => 128,
            Err(_) => return false,
        };
        prefix.parse::<u8>().is_ok_and(|prefix| prefix <= longest)
    })
}

/// The network a request named by ID or name, as Docker reports it.
async fn find(
    server: &Server,
    docker: &DockerCli,
    id: &DockerObjectId,
) -> Result<Listed<DockerNetwork>, DockerFailure> {
    read(server, docker)
        .await?
        .into_iter()
        .find(|listed| listed.view.item.id == id.as_str() || listed.view.item.name == id.as_str())
        .ok_or(DockerFailure::NotFound)
}

/// `subject` becomes the network's name once it is known.
pub async fn remove(server: &Server, id: &DockerObjectId, subject: &mut String) -> Result<(), DockerFailure> {
    let docker = cli(server, CHANGE_TIMEOUT)?;
    let Listed { view, guard } = find(server, &docker, id).await?;
    subject.clone_from(&view.item.name);
    ensure_removable(&view.item, guard.as_ref())?;
    docker.networks().rm(view.item.id.as_str()).run().await?;
    Ok(())
}

pub async fn connect(
    server: &Server,
    network: &DockerObjectId,
    container: &DockerObjectId,
) -> Result<(), DockerFailure> {
    let docker = cli(server, CHANGE_TIMEOUT)?;
    docker
        .networks()
        .connect(network.as_str(), container.as_str())
        .run()
        .await?;
    Ok(())
}

pub async fn disconnect(
    server: &Server,
    network: &DockerObjectId,
    container: &DockerObjectId,
) -> Result<(), DockerFailure> {
    let docker = cli(server, CHANGE_TIMEOUT)?;
    let name = find(server, &docker, network).await?.view.item.name;
    if PANEL.contains(&name.as_str()) {
        return Err(DockerFailure::Protected(PANEL_REASON.into()));
    }
    let target = containers::find(server, &docker, container).await?;
    // Taking the proxy or the panel off a network cuts the routes through it.
    if let Some(lock @ ContainerLock::System) = target.lock {
        return Err(DockerFailure::Protected(lock.reason().into()));
    }
    docker
        .networks()
        .disconnect(name.as_str(), target.id.as_str())
        .run()
        .await?;
    Ok(())
}
