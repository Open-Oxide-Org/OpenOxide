//! Volumes on a server.

use std::collections::{HashMap, HashSet};

use os::docker::{DockerCli, VolumeInspect};
use serde_json::Value;

use super::ownership::{Facts, Ownership};
use super::prune::{Guard, Listed, ensure_removable};
use super::usage::{
    Attachment, attachments, database_failure, labelled, load_ownership, measured, owner_by_use, users,
};
use super::{CHANGE_TIMEOUT, DockerFailure, DockerObjectId, IDS_PER_COMMAND, LIST_TIMEOUT, cli};
use crate::http::dto::docker::{DockerItem, DockerOwner, DockerVolume, StoreVolume};
use crate::models::{Server, Service, ServiceBackup, ServiceMount};
use crate::services::deploy::is_volume_name;

/// The panel's database volume under Swarm.
const PANEL_VOLUME: &str = "openoxide-storage";
const PANEL_REASON: &str = "OpenOxide keeps its own data here.";

/// Volume names that services declare, whether or not a container holds them now.
async fn declared_by_services(services: &[Service]) -> laravel::Result<HashMap<String, u64>> {
    let mut declared = HashMap::new();
    for backup in ServiceBackup::query().get().await? {
        declared.insert(backup.volume_name, backup.service_id);
    }
    for mount in ServiceMount::query().get().await? {
        if !matches!(mount.mount_type.as_str(), "file" | "bind") {
            declared.insert(mount.source, mount.service_id);
        }
    }
    for service in services {
        let Some(yaml) = &service.compose_yaml else { continue };
        for name in compose_volume_names(yaml) {
            declared.insert(name, service.id);
        }
    }
    Ok(declared)
}

/// The volumes a compose file names itself. The rest are prefixed and labelled with the project.
fn compose_volume_names(yaml: &str) -> Vec<String> {
    let Ok(document) = serde_yaml_ng::from_str::<serde_yaml_ng::Value>(yaml) else {
        return Vec::new();
    };
    let Some(volumes) = document.get("volumes").and_then(|volumes| volumes.as_mapping()) else {
        return Vec::new();
    };
    volumes
        .iter()
        .filter_map(|(key, spec)| {
            let external = spec.get("external").and_then(|external| external.as_bool());
            spec.get("name")
                .and_then(|name| name.as_str())
                .or_else(|| key.as_str().filter(|_| external == Some(true)))
                .map(str::to_string)
        })
        .collect()
}

/// The volumes a command at a time, so that the host agent accepts it.
async fn inspected(docker: &DockerCli) -> Result<Vec<VolumeInspect>, DockerFailure> {
    let listed = docker.volumes().list().list().await?;
    let names: Vec<String> = listed.into_iter().map(|volume| volume.name).collect();
    let mut volumes = Vec::with_capacity(names.len());
    for chunk in names.chunks(IDS_PER_COMMAND) {
        let batch = docker
            .volumes()
            .inspect_cmd(chunk[0].as_str())
            .volumes(chunk[1..].iter().map(String::as_str))
            .list()
            .await?;
        volumes.extend(batch);
    }
    Ok(volumes)
}

pub(super) async fn read(server: &Server, docker: &DockerCli) -> Result<Vec<Listed<DockerVolume>>, DockerFailure> {
    // A volume can be removed between listing it and reading it.
    let volumes = match inspected(docker).await {
        Err(DockerFailure::NotFound) => inspected(docker).await,
        result => result,
    }?;
    let attachments = attachments(docker).await?;
    let services = Service::query().get().await.map_err(database_failure)?;
    let declared = declared_by_services(&services).await.map_err(database_failure)?;
    let existing: HashSet<u64> = services.iter().map(|service| service.id).collect();
    let mut facts: Vec<Facts> = attachments.iter().map(|attachment| attachment.facts.clone()).collect();
    facts.extend(volumes.iter().map(|volume| labelled(&volume.name, &volume.labels)));
    facts.extend(declared.values().map(|id| Facts {
        service_label: id.to_string(),
        ..Facts::default()
    }));
    let ownership = load_ownership(server, &facts).await?;
    let sizes = measured(server).await.map(|usage| usage.volumes).unwrap_or_default();

    Ok(volumes
        .into_iter()
        .map(|volume| {
            let own = labelled(&volume.name, &volume.labels);
            let holds = |attachment: &Attachment| attachment.mounts_volume(&volume.name);
            let declared_by = declared.get(&volume.name).copied();
            let owner = owner_of(&ownership, &attachments, holds, &own, declared_by);
            let labelled_for_service = own.service_label.parse::<u64>().is_ok_and(|id| existing.contains(&id));
            let guard = if volume.name == PANEL_VOLUME || owner == DockerOwner::System {
                Some(Guard::Protected(PANEL_REASON))
            } else {
                (declared_by.is_some() || labelled_for_service || matches!(owner, DockerOwner::Service { .. }))
                    .then_some(Guard::Service)
            };
            Listed {
                view: DockerVolume {
                    item: DockerItem {
                        id: volume.name.clone(),
                        used_by: users(&attachments, holds),
                        locked: guard.as_ref().map(|guard| guard.reason().to_string()),
                        owner,
                        name: volume.name.clone(),
                    },
                    size: sizes.get(&volume.name).copied(),
                    browsable: volume.driver == "local" && volume.options.is_empty(),
                    driver: volume.driver,
                    mountpoint: volume.mountpoint,
                },
                guard,
            }
        })
        .collect())
}

fn owner_of(
    ownership: &Ownership,
    attachments: &[Attachment],
    holds: impl Fn(&Attachment) -> bool,
    own: &Facts,
    declared_by: Option<u64>,
) -> DockerOwner {
    let declared = declared_by.map(|id| {
        ownership.owner(&Facts {
            service_label: id.to_string(),
            ..Facts::default()
        })
    });
    match declared {
        Some(owner @ DockerOwner::Service { .. }) => owner,
        _ => owner_by_use(ownership, attachments, holds, own),
    }
}

pub async fn list(server: &Server) -> Result<Vec<DockerVolume>, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    Ok(read(server, &docker)
        .await?
        .into_iter()
        .map(|listed| listed.view)
        .collect())
}

pub async fn inspect(server: &Server, name: &DockerObjectId) -> Result<Value, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    Ok(docker.volumes().inspect_raw(name.as_str()).await?)
}

pub async fn create(server: &Server, volume: &StoreVolume) -> Result<(), DockerFailure> {
    if !is_volume_name(&volume.name) {
        return Err(DockerFailure::InvalidId);
    }
    let docker = cli(server, CHANGE_TIMEOUT)?;
    let volumes = docker.volumes();
    let mut create = volumes.create(volume.name.as_str());
    for (key, value) in volume.labels.iter().flatten() {
        if key.is_empty() || key.starts_with('-') || key.contains('=') {
            return Err(DockerFailure::Invalid("That is not a label name.".into()));
        }
        create = create.label(key, value);
    }
    create.run().await?;
    Ok(())
}

pub async fn remove(server: &Server, name: &DockerObjectId) -> Result<(), DockerFailure> {
    let docker = cli(server, CHANGE_TIMEOUT)?;
    let listed = read(server, &docker).await?;
    let Listed { view, guard } = listed
        .into_iter()
        .find(|listed| listed.view.item.name == name.as_str())
        .ok_or(DockerFailure::NotFound)?;
    ensure_removable(&view.item, guard.as_ref())?;
    docker.volumes().rm(name.as_str()).run().await?;
    Ok(())
}
