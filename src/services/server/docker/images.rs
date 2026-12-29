//! Images on a server.

use os::docker::DockerCli;
use os::docker::ImageSummary;
use os::docker::core::Platform;
use os::docker::inventory::InventoryKind;
use os::docker::parse_docker_size;
use serde_json::Value;

use super::ownership::Facts;
use super::prune::{Guard, Listed, ensure_removable};
use super::usage::{Attachment, attachments, load_ownership, owner_by_use, users};
use super::{
    CHANGE_TIMEOUT, DockerFailure, DockerObjectId, ImageReference, LIST_TIMEOUT, PULL_TIMEOUT, cli, mask_env,
    read_inventory,
};
use crate::http::dto::docker::{DockerImage, DockerItem, ImagePlatform};
use crate::models::Server;

/// The updater's local tags; its rollback runs one of them.
const MANAGED_REPOSITORY: &str = "openoxide-managed";
const MANAGED_REASON: &str = "The OpenOxide updater needs this image.";
const NONE: &str = "<none>";

/// One row per image, however many tags it has.
struct Image {
    id: String,
    repositories: Vec<String>,
    tags: Vec<String>,
    size: u64,
    created_at: Option<String>,
}

fn grouped(listed: Vec<ImageSummary>) -> Vec<Image> {
    let mut images: Vec<Image> = Vec::new();
    for row in listed {
        let index = match images.iter().position(|image| image.id == row.id) {
            Some(index) => index,
            None => {
                images.push(Image {
                    size: parse_docker_size(&row.size).unwrap_or(0),
                    created_at: timestamp(&row.created_at),
                    id: row.id,
                    repositories: Vec::new(),
                    tags: Vec::new(),
                });
                images.len() - 1
            }
        };
        let image = &mut images[index];
        if row.repository != NONE {
            if row.tag != NONE {
                // The containerd store can list one reference twice.
                let tag = format!("{}:{}", row.repository, row.tag);
                if !image.tags.contains(&tag) {
                    image.tags.push(tag);
                }
            }
            image.repositories.push(row.repository);
        }
    }
    images
}

/// `2026-01-02 10:00:00 +0530 IST` as RFC 3339, which the page can read.
fn timestamp(printed: &str) -> Option<String> {
    let mut parts = printed.split_whitespace();
    let (date, time, offset) = (parts.next()?, parts.next()?, parts.next()?);
    let (hours, minutes) = offset.split_at_checked(3)?;
    Some(format!("{date}T{time}{hours}:{minutes}"))
}

pub(super) async fn read(server: &Server, docker: &DockerCli) -> Result<Vec<Listed<DockerImage>>, DockerFailure> {
    let mut inventory = read_inventory(server, docker, InventoryKind::Images).await?;
    let attachments = attachments(&inventory)?;
    let images = grouped(std::mem::take(&mut inventory.images));
    let mut facts: Vec<Facts> = attachments.iter().map(|attachment| attachment.facts.clone()).collect();
    facts.extend(images.iter().map(repository_facts));
    let ownership = load_ownership(server, &facts).await?;

    Ok(images
        .into_iter()
        .map(|image| {
            let managed = image
                .repositories
                .iter()
                .any(|repository| repository == MANAGED_REPOSITORY);
            let holds = |attachment: &Attachment| attachment.uses_image(&image.id);
            let owner = match managed {
                true => crate::http::dto::docker::DockerOwner::System,
                false => owner_by_use(&ownership, &attachments, holds, &repository_facts(&image)),
            };
            let guard = managed.then_some(Guard::Protected(MANAGED_REASON));
            let used_by = users(&attachments, holds);
            Listed {
                view: DockerImage {
                    item: DockerItem {
                        name: image.tags.first().cloned().unwrap_or_default(),
                        locked: guard.as_ref().map(|guard| guard.reason().to_string()),
                        used_by,
                        owner,
                        id: image.id,
                    },
                    tags: image.tags,
                    size: image.size,
                    created_at: image.created_at,
                },
                guard,
            }
        })
        .collect())
}

/// Images built for a service carry its name.
fn repository_facts(image: &Image) -> Facts {
    Facts {
        name: image.repositories.first().cloned().unwrap_or_default(),
        ..Facts::default()
    }
}

pub async fn list(server: &Server) -> Result<Vec<DockerImage>, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    Ok(read(server, &docker)
        .await?
        .into_iter()
        .map(|listed| listed.view)
        .collect())
}

pub async fn inspect(server: &Server, id: &DockerObjectId) -> Result<Value, DockerFailure> {
    let docker = cli(server, LIST_TIMEOUT)?;
    let mut report = docker.images().inspect_raw(id.as_str()).await?;
    mask_env(&mut report);
    Ok(report)
}

pub async fn pull(server: &Server, reference: &ImageReference, platform: ImagePlatform) -> Result<(), DockerFailure> {
    let docker = cli(server, PULL_TIMEOUT)?;
    let images = docker.images();
    let pull = images.pull(reference.as_str());
    let pull = match platform {
        ImagePlatform::ServerDefault => pull,
        ImagePlatform::LinuxAmd64 => pull.platform(Platform::LinuxAmd64),
        ImagePlatform::LinuxArm64 => pull.platform(Platform::LinuxArm64),
        ImagePlatform::LinuxArmV7 => pull.platform(Platform::LinuxArmV7),
    };
    pull.pull().await?;
    Ok(())
}

/// With a `reference`, only that tag is removed.
pub async fn remove(
    server: &Server,
    id: &DockerObjectId,
    reference: Option<&ImageReference>,
) -> Result<(), DockerFailure> {
    let docker = cli(server, CHANGE_TIMEOUT)?;
    let listed = read(server, &docker).await?;
    let Listed { view, guard } = listed
        .into_iter()
        .find(|listed| is_named_by(&listed.view.item.id, id.as_str()))
        .ok_or(DockerFailure::NotFound)?;
    ensure_removable(&view.item, guard.as_ref())?;
    // A tag of another image would slip past the checks just made on this one.
    let target = match reference {
        Some(reference) if view.tags.iter().any(|tag| tag == reference.as_str()) => reference.as_str(),
        Some(_) => return Err(DockerFailure::NotFound),
        None => view.item.id.as_str(),
    };
    docker.images().rm(target).run().await?;
    Ok(())
}

/// Whether `given` is the image's whole ID, or enough of it to be a short one.
fn is_named_by(id: &str, given: &str) -> bool {
    let hex = |text: &'_ str| text.strip_prefix("sha256:").unwrap_or(text).to_string();
    let (id, given) = (hex(id), hex(given));
    given.len() >= 12 && id.starts_with(&given)
}
