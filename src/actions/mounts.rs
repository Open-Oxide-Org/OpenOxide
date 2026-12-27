//! A service's volumes, bind mounts and config files. Callers authorize the service first.

use laravel::model::{create, update};
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::services::SaveServiceMount;
use crate::models::{AuditChange, Service, ServiceKind, ServiceMount, User};
use crate::services::deploy::{is_file_name, is_volume_name};

fn validate_mount(service: &Service, form: &SaveServiceMount) -> laravel::Result<()> {
    if !matches!(form.mount_type.as_str(), "volume" | "bind" | "file") {
        invalid!(mount_type => "Unknown mount type.");
    }
    if service.kind == ServiceKind::Compose && form.mount_type != "file" {
        invalid!(mount_type => "Declare volumes in the compose file; only config files can be added here.");
    }
    if form.mount_type == "file" && !is_file_name(&form.source) {
        invalid!(source => "Use a plain file name such as app.conf.");
    }
    if form.mount_type == "bind" && !form.source.starts_with('/') {
        invalid!(source => "Host path must be absolute.");
    }
    if form.source.contains(':') {
        invalid!(source => "Source cannot contain a colon.");
    }
    if form.mount_type == "volume" && !is_volume_name(&form.source) {
        invalid!(source => "Use a volume name such as app_data: letters, numbers, dots, dashes and underscores.");
    }
    // A compose file mounts its config files itself, so there is no target to check.
    if service.kind != ServiceKind::Compose && (!form.target.starts_with('/') || form.target.contains(':')) {
        invalid!(target => "Container path must be absolute and contain no colon.");
    }
    Ok(())
}

/// Docker refuses to create a container with two mounts on one path.
async fn ensure_free_target(service: &Service, target: &str, current: Option<u64>) -> laravel::Result<()> {
    if service.kind == ServiceKind::Compose {
        return Ok(());
    }
    let taken = ServiceMount::query()
        .filter(ServiceMount::service_id.eq(service.id) & ServiceMount::target.eq(target))
        .get()
        .await?
        .into_iter()
        .any(|mount| Some(mount.id) != current);
    if taken {
        invalid!(target => "Another mount already uses this container path.");
    }
    Ok(())
}

pub async fn create(user: &User, service: &Service, form: &SaveServiceMount) -> laravel::Result<ServiceMount> {
    validate_mount(service, form)?;
    ensure_free_target(service, &form.target, None).await?;
    let source = form.source.as_str();
    let target = form.target.as_str();

    let mount = create!(ServiceMount {
        service_id: service.id,
        mount_type: &form.mount_type,
        source: source,
        target: target,
        content: form.content.as_deref(),
        read_only: form.read_only,
    })
    .await?;

    AuditRecorded::emit(
        user,
        "service.mount_added",
        "deployments",
        "service",
        Some(&service.name),
        Some(target),
    )
    .await;

    Ok(mount)
}

pub async fn update(
    user: &User,
    service: &Service,
    mut mount: ServiceMount,
    form: &SaveServiceMount,
) -> laravel::Result<ServiceMount> {
    validate_mount(service, form)?;
    ensure_free_target(service, &form.target, Some(mount.id)).await?;
    let target = form.target.clone();

    let before = mount.clone();
    update!(mount {
        mount_type: &form.mount_type,
        source: &form.source,
        target: &target,
        content: form.content.as_deref(),
        read_only: form.read_only,
    })
    .await?;

    AuditRecorded::emit_changed(
        user,
        "service.mount_updated",
        "deployments",
        "service_mount",
        Some(&target),
        None,
        AuditChange::between(&before, &mount).await,
    )
    .await;

    Ok(mount)
}

/// Removes the mount from the definition; the data in a volume stays.
pub async fn delete(user: &User, mount: ServiceMount) -> laravel::Result<()> {
    let target = mount.target.clone();
    mount.delete().await?;

    AuditRecorded::emit(
        user,
        "service.mount_deleted",
        "deployments",
        "service_mount",
        Some(&target),
        None,
    )
    .await;

    Ok(())
}
