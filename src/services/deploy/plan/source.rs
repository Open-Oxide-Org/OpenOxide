//! Where a service's source comes from: a repository checkout or an uploaded archive.

use super::{ComposeSource, compose_plan, compose_repository, non_blank, uses_image};
use crate::models::{Service, ServiceKind};
use crate::services::deploy::archive::{self, ArchiveKind};

/// The archive a Drop deployment unpacks.
#[derive(Debug, PartialEq, Eq)]
pub struct DropSource {
    /// On the application's storage disk.
    pub archive: String,
    pub kind: ArchiveKind,
}

/// Where a database service keeps its files on the host.
pub fn data_dir(service_id: u64) -> String {
    format!("/opt/openoxide/db/{service_id}/data")
}

/// The repository subdirectory a build starts from.
pub(super) fn source_dir(checkout: &str, build_path: Option<&str>) -> Result<String, String> {
    let path = build_path.unwrap_or_default().trim_matches('/');
    if path.split('/').any(|part| part == "..") {
        return Err("Build path must be a path inside the repository.".to_string());
    }
    Ok(match path {
        "" | "." => checkout.to_string(),
        path => format!("{checkout}/{path}"),
    })
}

pub(super) fn is_drop(service: &Service) -> bool {
    service
        .source_type
        .as_deref()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("DROP"))
}

/// Where a deployment checks out the repository of a service that [`takes_patches`].
pub fn checkout_dir(service: &Service) -> Result<String, String> {
    match service.kind {
        ServiceKind::Compose => match compose_plan(service, "")?.source {
            ComposeSource::Git { checkout, .. } => Ok(checkout),
            _ => Err("This service has no repository checkout.".to_string()),
        },
        _ => Ok(app_dir(service.id)),
    }
}

pub(super) fn app_dir(service_id: u64) -> String {
    format!("/opt/openoxide/apps/{service_id}")
}

/// Whether a deployment of this service fetches a Git checkout, which is what patches change.
pub fn takes_patches(service: &Service) -> bool {
    match service.kind {
        ServiceKind::App => !uses_image(service) && !is_drop(service) && non_blank(&service.repo_url).is_some(),
        ServiceKind::Compose => compose_repository(service).is_some(),
        ServiceKind::Database => false,
    }
}

/// The archive a Drop service builds, or `None` for a service that builds a repository.
pub(super) fn drop_source(service: &Service) -> Result<Option<DropSource>, String> {
    if !is_drop(service) {
        return Ok(None);
    }
    let archive = non_blank(&service.drop_archive_path).ok_or("Upload an archive before deploying this service.")?;
    let kind = ArchiveKind::of_path(archive).ok_or("The stored archive has an unknown type. Upload it again.")?;
    Ok(Some(DropSource {
        archive: archive.to_string(),
        kind,
    }))
}

/// Where a Drop build starts: inside the directory the archive unpacks into, if it has just one.
pub fn drop_source_dir(service: &Service, dir: &str) -> Result<String, String> {
    let root = match non_blank(&service.drop_archive_root) {
        Some(root) => format!("{dir}/{root}"),
        None => dir.to_string(),
    };
    let build_path = archive::build_path(service.drop_build_path.as_deref().unwrap_or_default())?;
    source_dir(&root, Some(&build_path))
}

pub(super) fn validate_repository<'a>(repo_url: &'a str, branch: &str) -> Result<&'a str, String> {
    if repo_url.is_empty() {
        return Err("Service has no repository URL.".to_string());
    }
    if repo_url.starts_with('-') || branch.is_empty() || branch.starts_with('-') {
        return Err("Invalid repository URL or branch.".to_string());
    }
    Ok(repo_url)
}
