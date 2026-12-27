use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::destinations::DestinationResource;
use crate::http::dto::destinations::{StoreDestination, UpdateDestination};
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::models::{Destination, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<DestinationResource>>> {
    let scope = Workspace::active(&user).await?.scope();
    let page = Destination::query()
        .filter(crate::in_workspace!(Destination, scope))
        .order_by(Destination::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<DestinationResource>> {
    Ok(Json(lookup::destination(&user, id).await?.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreDestination>,
) -> laravel::Result<(StatusCode, Json<DestinationResource>)> {
    let destination = actions::destinations::create(&user, &form).await?;
    let destination = Destination::query().find_or_fail(destination.id).await?;

    Ok((StatusCode::CREATED, Json(destination.into())))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<UpdateDestination>,
) -> laravel::Result<Json<DestinationResource>> {
    let destination = lookup::destination(&user, id).await?;
    let destination = actions::destinations::update(&user, destination, &form).await?;

    Ok(Json(destination.into()))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let destination = lookup::destination(&user, id).await?;
    actions::destinations::delete(&user, destination).await??;

    Ok(StatusCode::NO_CONTENT)
}
