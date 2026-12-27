use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::ssh_keys::{PatchSshKey, SshKeyResource};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::dto::ssh_keys::{StoreSshKey, UpdateSshKey};
use crate::models::{SshKey, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<SshKeyResource>>> {
    let scope = Workspace::active(&user).await?.scope();
    let page = SshKey::query()
        .filter(crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
        .order_by(SshKey::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<SshKeyResource>> {
    Ok(Json(lookup::ssh_key(&user, id).await?.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreSshKey>,
) -> laravel::Result<(StatusCode, Json<SshKeyResource>)> {
    let key = actions::ssh_keys::create(&user, &form).await?;
    let key = SshKey::query().find_or_fail(key.id).await?;

    Ok((StatusCode::CREATED, Json(key.into())))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(patch): Valid<PatchSshKey>,
) -> laravel::Result<Json<SshKeyResource>> {
    let key = lookup::ssh_key(&user, id).await?;
    let form = UpdateSshKey {
        name: patch.name.present().unwrap_or(&key.name).clone(),
        public_key: patch.public_key,
        private_key: patch.private_key,
    };
    let key = actions::ssh_keys::update(&user, key, &form).await?;

    Ok(Json(key.into()))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let key = lookup::ssh_key(&user, id).await?;
    actions::ssh_keys::delete(&user, key).await??;

    Ok(StatusCode::NO_CONTENT)
}
