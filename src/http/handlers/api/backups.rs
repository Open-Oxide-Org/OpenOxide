use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;
use laravel::validation::invalid;

use super::lookup;
use crate::actions;
use crate::http::dto::api::backups::{BackupResource, PatchBackup};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::services::SaveServiceBackup;
use crate::models::{ServiceBackup, User};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Params(service_id): Params<u64>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<BackupResource>>> {
    let service = lookup::service(&user, service_id).await?;
    let page = ServiceBackup::query()
        .filter(ServiceBackup::service_id.eq(service.id))
        .order_by(ServiceBackup::id.asc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<BackupResource>> {
    let (backup, _) = lookup::backup(&user, id).await?;

    Ok(Json(backup.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(service_id): Params<u64>,
    Valid(form): Valid<SaveServiceBackup>,
) -> laravel::Result<(StatusCode, Json<BackupResource>)> {
    let service = lookup::service(&user, service_id).await?;
    lookup::ensure_destination(&user, form.destination_id).await?;
    let backup = actions::backups::create_rule(&user, &service, &form).await?;
    let backup = ServiceBackup::query().find_or_fail(backup.id).await?;

    Ok((StatusCode::CREATED, Json(backup.into())))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(patch): Valid<PatchBackup>,
) -> laravel::Result<Json<BackupResource>> {
    let (backup, service) = lookup::backup(&user, id).await?;
    let sent_destination = patch.destination_id.present().copied().flatten();
    lookup::ensure_destination(&user, sent_destination).await?;
    let form = patch.onto(&backup);
    // The create body's cross-field rule, applied to what the patch leaves behind.
    let filled = |value: &Option<String>| value.as_deref().is_some_and(|value| !value.trim().is_empty());
    if filled(&form.compose_service) && !filled(&form.db_type) {
        invalid!(db_type => "The db type field is required with compose service.");
    }
    let backup = actions::backups::update_rule(&user, &service, backup, &form).await?;

    Ok(Json(backup.into()))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let (backup, _) = lookup::backup(&user, id).await?;
    actions::backups::delete_rule(&user, backup).await?;

    Ok(StatusCode::NO_CONTENT)
}
