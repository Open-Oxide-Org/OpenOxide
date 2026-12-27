use laravel::auth::Authenticated;
use laravel::http::{Json, Query, StatusCode};
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::environments::{EnvironmentResource, PatchEnvironment, StoreEnvironment};
use crate::http::dto::environments::{SaveEnvironment, UpdateEnvironment};
use crate::http::dto::errors::ApiError;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::models::{Environment, Service, User};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Params(project_id): Params<u64>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<EnvironmentResource>>> {
    let (_, project) = lookup::project(&user, project_id).await?;
    let page = Environment::query()
        .filter(Environment::project_id.eq(project.id))
        .order_by(Environment::id.asc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;

    Ok(Json(ResultList::from_page(page)))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Params(project_id): Params<u64>,
    Valid(input): Valid<StoreEnvironment>,
) -> laravel::Result<(StatusCode, Json<EnvironmentResource>)> {
    let (_, project) = lookup::project(&user, project_id).await?;
    let form = SaveEnvironment {
        name: input.name.clone(),
        description: input.description.clone(),
    };
    let environment = actions::environments::create(&user, &project, &form).await?;
    let environment = Environment::find_or_fail(environment.id).await?;

    Ok((StatusCode::CREATED, Json(environment.into())))
}

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<EnvironmentResource>> {
    Ok(Json(lookup::environment(&user, id).await?.into()))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(patch): Valid<PatchEnvironment>,
) -> laravel::Result<Json<EnvironmentResource>> {
    let environment = lookup::environment(&user, id).await?;
    let form = UpdateEnvironment {
        name: patch.name.present().unwrap_or(&environment.name).clone(),
        description: patch.description.present().unwrap_or(&environment.description).clone(),
    };
    let environment = actions::environments::update(&user, environment, &form).await?;

    Ok(Json(environment.into()))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let environment = lookup::environment(&user, id).await?;
    let siblings = Environment::query()
        .filter(Environment::project_id.eq(environment.project_id))
        .count()
        .await?;
    if siblings <= 1 {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "last_environment",
            "A project needs at least one environment.",
        ));
    }
    let occupied = Service::query()
        .filter(Service::environment_id.eq(Some(environment.id)))
        .exists()
        .await?;
    if occupied {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "environment_not_empty",
            "Move or delete the services in this environment first.",
        ));
    }
    actions::environments::delete(&user, environment).await?;

    Ok(StatusCode::NO_CONTENT)
}
