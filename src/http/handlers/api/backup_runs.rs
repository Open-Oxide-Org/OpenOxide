use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::backups::BackupRunResource;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::models::{ServiceBackupRun, User};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Params(backup_id): Params<u64>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<BackupRunResource>>> {
    let (backup, _) = lookup::backup(&user, backup_id).await?;
    let page = ServiceBackupRun::query()
        .filter(ServiceBackupRun::service_backup_id.eq(backup.id))
        .order_by(ServiceBackupRun::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

/// Queues a run now and answers with its history entry.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(backup_id): Params<u64>,
) -> laravel::Result<(StatusCode, Json<BackupRunResource>)> {
    let (backup, _) = lookup::backup(&user, backup_id).await?;
    actions::backups::run(&user, &backup).await?;
    let run = ServiceBackupRun::query()
        .filter(ServiceBackupRun::service_backup_id.eq(backup.id))
        .order_by(ServiceBackupRun::id.desc())
        .first_or_fail()
        .await?;

    Ok((StatusCode::ACCEPTED, Json(run.into())))
}
