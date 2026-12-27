//! Removing unused images, volumes and networks, one by one and only what a preview showed.

use std::collections::HashSet;

use laravel::cache;
use laravel::prelude::*;
use os::docker::DockerCli;

use super::usage::database_failure;
use super::{DockerFailure, DockerObjectId, ImageReference, PRUNE_TIMEOUT, cli, images, networks, volumes};
use crate::http::dto::docker::{DockerItem, PrunableResource, PrunePreview, PruneResult, PruneSkip};
use crate::models::{Deployment, DeploymentStatus, Server, Service};
use crate::services::server::cleanup;

/// Why a resource is kept even while nothing uses it.
#[derive(Debug)]
pub enum Guard {
    Protected(&'static str),
    Service,
}

const SERVICE_DATA: &str = "A service keeps its data here.";

impl Guard {
    pub fn reason(&self) -> &'static str {
        match self {
            Self::Protected(reason) => reason,
            Self::Service => SERVICE_DATA,
        }
    }

    fn refusal(&self) -> DockerFailure {
        match self {
            Self::Protected(reason) => DockerFailure::Protected((*reason).into()),
            Self::Service => DockerFailure::ManagedByService(SERVICE_DATA.into()),
        }
    }
}

/// A listed resource and what keeps it.
#[derive(Debug)]
pub struct Listed<T> {
    pub view: T,
    pub guard: Option<Guard>,
}

/// Refuses a removal for what keeps the resource, or for the containers using it.
pub fn ensure_removable(item: &DockerItem, guard: Option<&Guard>) -> Result<(), DockerFailure> {
    match guard {
        Some(guard) => Err(guard.refusal()),
        None if item.used_by.is_empty() => Ok(()),
        None => Err(DockerFailure::InUse(format!("In use by {}.", item.used_by.join(", ")))),
    }
}

struct Candidate {
    item: DockerItem,
    guard: Option<Guard>,
    /// What `rm` is given, in order.
    targets: Vec<String>,
}

async fn candidates(
    server: &Server,
    docker: &DockerCli,
    resource: PrunableResource,
) -> Result<Vec<Candidate>, DockerFailure> {
    Ok(match resource {
        PrunableResource::Images => images::read(server, docker)
            .await?
            .into_iter()
            .map(|Listed { view, guard }| Candidate {
                // An image with several tags is only deleted once each of them is.
                targets: match view.tags.is_empty() {
                    true => vec![view.item.id.clone()],
                    false => view.tags,
                },
                item: view.item,
                guard,
            })
            .collect(),
        PrunableResource::Volumes => volumes::read(server, docker)
            .await?
            .into_iter()
            .map(|Listed { view, guard }| Candidate {
                targets: vec![view.item.name.clone()],
                item: view.item,
                guard,
            })
            .collect(),
        PrunableResource::Networks => networks::read(server, docker)
            .await?
            .into_iter()
            .map(|Listed { view, guard }| Candidate {
                targets: vec![view.item.id.clone()],
                item: view.item,
                guard,
            })
            .collect(),
    })
}

pub async fn preview(server: &Server, resource: PrunableResource) -> Result<PrunePreview, DockerFailure> {
    let docker = cli(server, PRUNE_TIMEOUT)?;
    let mut preview = PrunePreview {
        items: Vec::new(),
        skipped: Vec::new(),
    };
    for Candidate { item, guard, .. } in candidates(server, &docker, resource).await? {
        match guard {
            _ if !item.used_by.is_empty() => {}
            None => preview.items.push(item),
            Some(guard) => preview.skipped.push(PruneSkip {
                id: item.id,
                reason: guard.reason().into(),
            }),
        }
    }
    Ok(preview)
}

/// Removes those of `ids` that are still unused and unprotected, without `--force`.
pub async fn run(server: &Server, resource: PrunableResource, ids: &[String]) -> Result<PruneResult, DockerFailure> {
    for id in ids {
        DockerObjectId::parse(id)?;
    }
    cache::lock(&format!("servers.{}.cleanup", server.id), 35.minutes())
        .map_err(database_failure)?
        .get(async || Ok(remove_each(server, resource, ids).await))
        .await
        .map_err(database_failure)?
        .ok_or_else(|| DockerFailure::Busy("A cleanup is already running on this server.".into()))?
}

async fn remove_each(
    server: &Server,
    resource: PrunableResource,
    ids: &[String],
) -> Result<PruneResult, DockerFailure> {
    // A deployment creates networks and pulls images before any container holds them.
    if resource != PrunableResource::Volumes && deploying(server).await.map_err(database_failure)? {
        return Err(DockerFailure::Busy(
            "A deployment is running on this server. Try again when it has finished.".into(),
        ));
    }
    let docker = cli(server, PRUNE_TIMEOUT)?;
    let listed = candidates(server, &docker, resource).await?;
    let mut result = PruneResult {
        removed: Vec::new(),
        skipped: Vec::new(),
    };
    let mut seen = HashSet::new();
    for id in ids.iter().filter(|id| seen.insert(id.as_str())) {
        let outcome = match listed.iter().find(|candidate| candidate.item.id == *id) {
            None => Err(DockerFailure::NotFound),
            Some(candidate) => match ensure_removable(&candidate.item, candidate.guard.as_ref()) {
                Ok(()) => remove(&docker, resource, &candidate.targets).await,
                refused => refused,
            },
        };
        match outcome {
            Ok(()) => result.removed.push(id.clone()),
            Err(failure) => result.skipped.push(PruneSkip {
                id: id.clone(),
                reason: failure.to_string(),
            }),
        }
    }
    Ok(result)
}

async fn remove(docker: &DockerCli, resource: PrunableResource, targets: &[String]) -> Result<(), DockerFailure> {
    for target in targets {
        let removed = match resource {
            PrunableResource::Images => {
                let target = ImageReference::parse(target)?;
                docker.images().rm(target.as_str()).run().await.map(drop)
            }
            PrunableResource::Volumes => docker.volumes().rm(target).run().await.map(drop),
            PrunableResource::Networks => docker.networks().rm(target).run().await.map(drop),
        };
        match removed.map_err(DockerFailure::from) {
            // Removing an image can take its untagged parents with it.
            Ok(()) | Err(DockerFailure::NotFound) => {}
            Err(failure) => return Err(failure),
        }
    }
    Ok(())
}

async fn deploying(server: &Server) -> laravel::Result<bool> {
    let members: Vec<u64> = cleanup::cluster_members(server)
        .await?
        .iter()
        .map(|member| member.id)
        .collect();
    let services: Vec<u64> = Service::query()
        .filter(Service::server_id.is_in(members))
        .get()
        .await?
        .iter()
        .map(|service| service.id)
        .collect();
    if services.is_empty() {
        return Ok(false);
    }
    let active = Deployment::query()
        .filter(Deployment::service_id.is_in(services) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .get()
        .await?;
    Ok(!active.is_empty())
}
