use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::services::{SaveServicePatch, ServicePatchContents};
use crate::http::handlers::projects::services as service_handlers;
use crate::models::{Service, ServicePatch, ServicePolicy, User};

/// The patch and its service, for a user who may update that service.
pub(super) async fn authorized(user: &User, patch_id: u64) -> laravel::Result<(ServicePatch, Service)> {
    let patch = ServicePatch::find_or_fail(patch_id).await?;
    let service = Service::query()
        .with(Service::project)
        .find_or_fail(patch.service_id)
        .await?;
    user.authorize(ServicePolicy::update, &service).await?;
    Ok((patch, service))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServicePatch>,
) -> laravel::Result<Redirect> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;
    actions::patches::create(&user, &service, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Saved. Applies on the next deploy."))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    patch: ServicePatch,
) -> laravel::Result<Json<ServicePatchContents>> {
    let (patch, _) = authorized(&user, patch.id).await?;

    Ok(Json(ServicePatchContents {
        id: patch.id,
        operation: patch.operation,
        file_text: patch
            .content
            .as_ref()
            .map(|content| content.as_str().to_string())
            .unwrap_or_default(),
        file_path: patch.path,
        base_blob: patch.base_blob,
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    patch: ServicePatch,
    Valid(form): Valid<SaveServicePatch>,
) -> laravel::Result<Redirect> {
    let (patch, service) = authorized(&user, patch.id).await?;
    actions::patches::update(&user, &service, patch, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Saved. Applies on the next deploy."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, patch: ServicePatch) -> laravel::Result<Redirect> {
    let (patch, service) = authorized(&user, patch.id).await?;
    actions::patches::delete(&user, patch).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Patch removed. Applies on the next deploy."))
}
