use laravel::auth::Authenticated;
use laravel::prelude::*;

use super::service_patches::authorized;
use crate::actions;
use crate::http::dto::services::SaveServicePatchState;
use crate::http::handlers::projects::services as service_handlers;
use crate::models::{ServicePatch, User};

pub async fn update(
    Authenticated(user): Authenticated<User>,
    patch: ServicePatch,
    Valid(form): Valid<SaveServicePatchState>,
) -> laravel::Result<Redirect> {
    let (patch, service) = authorized(&user, patch.id).await?;
    actions::patches::set_enabled(&user, patch, form.enabled).await?;
    let status = if form.enabled {
        "Patch enabled. Applies on the next deploy."
    } else {
        "Patch disabled. Applies on the next deploy."
    };

    Ok(redirect!(service_handlers::show, &service).with("status", status))
}
