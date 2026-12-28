//! A service's patchfiles. Callers authorize the service first.

use laravel::model::{create, update};
use laravel::validation::invalid;
use os::git::handles::is_object_id;

use crate::events::AuditRecorded;
use crate::http::dto::services::SaveServicePatch;
use crate::models::{AuditChange, PatchOperation, Service, ServicePatch, User};
use crate::services::deploy::{MAX_PATCH_BYTES, MAX_PATCHES, MAX_SERVICE_PATCH_BYTES, PatchPath};

struct Checked<'a> {
    content: Option<&'a str>,
    size: i32,
    base_blob: Option<&'a str>,
}

async fn check<'a>(
    service: &Service,
    form: &'a SaveServicePatch,
    current: Option<u64>,
) -> laravel::Result<Checked<'a>> {
    if !service.takes_patches() {
        invalid!(file_path => "Patches need a service that builds from a Git repository.");
    }
    let path = match PatchPath::parse(&form.file_path) {
        Ok(path) => path,
        Err(error) => invalid!(file_path => error),
    };
    let content = (form.operation != PatchOperation::Delete).then(|| form.file_text.as_deref().unwrap_or_default());
    let size = content.map_or(0, str::len);
    if content.is_some_and(|content| content.contains('\0')) {
        invalid!(file_text => "Only text files can be patched.");
    }
    if size > MAX_PATCH_BYTES {
        invalid!(file_text => "A patched file can be at most 256 KiB.");
    }

    let others: Vec<ServicePatch> = ServicePatch::query()
        .filter(ServicePatch::service_id.eq(service.id))
        .get()
        .await?
        .into_iter()
        .filter(|patch| Some(patch.id) != current)
        .collect();
    if others.len() >= MAX_PATCHES {
        invalid!(file_path => "A service can have at most 50 patches.");
    }
    for other in &others {
        if other.path == path.as_str() {
            invalid!(file_path => "Another patch already changes this file.");
        }
        if PatchPath::parse(&other.path).is_ok_and(|other| other.nests_with(&path)) {
            invalid!(file_path => format!("This conflicts with the patch for {}: a file cannot also be a folder.", other.path));
        }
    }
    let total: usize = others
        .iter()
        .map(|patch| usize::try_from(patch.size).unwrap_or_default())
        .sum();
    if total + size > MAX_SERVICE_PATCH_BYTES {
        invalid!(file_text => "All patches of a service can hold at most 1 MiB together.");
    }

    // A new file has nothing in the repository to have been written against.
    let base_blob = form
        .base_blob
        .as_deref()
        .filter(|blob| !blob.is_empty() && form.operation != PatchOperation::Create);
    if base_blob.is_some_and(|blob| !is_object_id(blob)) {
        invalid!(file_path => "Reload the repository file and save again.");
    }

    Ok(Checked {
        base_blob,
        content,
        size: i32::try_from(size).unwrap_or(i32::MAX),
    })
}

async fn audit(user: &User, action: &str, service: &Service, path: &str) {
    AuditRecorded::emit(user, action, "deployments", "service", Some(&service.name), Some(path)).await;
}

pub async fn create(user: &User, service: &Service, form: &SaveServicePatch) -> laravel::Result<ServicePatch> {
    let checked = check(service, form, None).await?;
    let patch = create!(ServicePatch {
        service_id: service.id,
        operation: form.operation,
        path: &form.file_path,
        content: checked.content,
        size: checked.size,
        base_blob: checked.base_blob,
        enabled: true,
    })
    .await?;
    audit(user, "service.patch_added", service, &patch.path).await;

    Ok(patch)
}

pub async fn update(
    user: &User,
    service: &Service,
    mut patch: ServicePatch,
    form: &SaveServicePatch,
) -> laravel::Result<ServicePatch> {
    let checked = check(service, form, Some(patch.id)).await?;
    let before = patch.clone();
    update!(patch {
        operation: form.operation,
        path: &form.file_path,
        content: checked.content,
        size: checked.size,
        // Without one, the next deployment records what the repository holds.
        base_blob: checked.base_blob,
    })
    .await?;
    AuditRecorded::emit_changed(
        user,
        "service.patch_updated",
        "deployments",
        "service_patch",
        Some(&patch.path),
        None,
        AuditChange::between(&before, &patch).await,
    )
    .await;

    Ok(patch)
}

pub async fn set_enabled(user: &User, mut patch: ServicePatch, enabled: bool) -> laravel::Result<ServicePatch> {
    if patch.enabled == enabled {
        return Ok(patch);
    }
    let before = patch.clone();
    update!(patch { enabled: enabled }).await?;
    let action = if enabled {
        "service.patch_enabled"
    } else {
        "service.patch_disabled"
    };
    AuditRecorded::emit_changed(
        user,
        action,
        "deployments",
        "service_patch",
        Some(&patch.path),
        None,
        AuditChange::between(&before, &patch).await,
    )
    .await;

    Ok(patch)
}

/// The next deployment leaves the file as the repository has it.
pub async fn delete(user: &User, patch: ServicePatch) -> laravel::Result<()> {
    let path = patch.path.clone();
    patch.delete().await?;
    AuditRecorded::emit(
        user,
        "service.patch_deleted",
        "deployments",
        "service_patch",
        Some(&path),
        None,
    )
    .await;

    Ok(())
}
