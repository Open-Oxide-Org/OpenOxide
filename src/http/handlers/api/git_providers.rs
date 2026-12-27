use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::git_providers::{GitProviderView, SaveGitProvider, UpdateGitProvider};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::http::handlers::git_providers::to_view;
use crate::models::{GitProvider, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<GitProviderView>>> {
    let scope = Workspace::active(&user).await?.scope();
    let page = GitProvider::query()
        .filter(crate::in_workspace!(GitProvider, scope))
        .order_by(GitProvider::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;
    let next_page_token = page.next_cursor().map(|cursor| cursor.to_string());
    let results = page.into_items().into_iter().map(to_view).collect();

    Ok(Json(ResultList {
        results,
        next_page_token,
    }))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<GitProviderView>> {
    Ok(Json(to_view(lookup::git_provider(&user, id).await?)))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveGitProvider>,
) -> laravel::Result<(StatusCode, Json<GitProviderView>)> {
    lookup::ensure_ssh_key(&user, form.ssh_key_id).await?;
    let provider = actions::git_providers::create(&user, &form).await?;
    let provider = GitProvider::query().find_or_fail(provider.id).await?;

    Ok((StatusCode::CREATED, Json(to_view(provider))))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<UpdateGitProvider>,
) -> laravel::Result<Json<GitProviderView>> {
    let provider = lookup::git_provider(&user, id).await?;
    lookup::ensure_ssh_key(&user, form.ssh_key_id.present().copied().flatten()).await?;
    let provider = actions::git_providers::update(&user, provider, &form).await?;

    Ok(Json(to_view(provider)))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let provider = lookup::git_provider(&user, id).await?;
    actions::git_providers::delete(&user, provider).await??;

    Ok(StatusCode::NO_CONTENT)
}
