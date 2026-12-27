use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::lookup;
use crate::actions;
use crate::http::dto::api::variables::{PatchVariables, ReplaceVariables, VariablesResource};
use crate::http::guards::ApiAccess;
use crate::models::{TokenScope, User};

use super::variable_input::{env_text, exact_json};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<VariablesResource>> {
    let environment = lookup::environment(&user, id).await?;

    Ok(Json(resource(&actions::variables::read(&environment), &access)))
}

pub async fn replace(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
    request: Request,
) -> laravel::Result<Json<VariablesResource>> {
    let environment = lookup::environment(&user, id).await?;
    let input: ReplaceVariables = exact_json(&request)?;
    let text = env_text(input)?;
    let environment =
        actions::variables::replace(&user, environment.id, (!text.is_empty()).then_some(text.as_str())).await?;

    Ok(Json(resource(&actions::variables::read(&environment), &access)))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
    request: Request,
) -> laravel::Result<Json<VariablesResource>> {
    let environment = lookup::environment(&user, id).await?;
    let input: PatchVariables = exact_json(&request)?;
    let environment = actions::variables::patch(&user, environment.id, &input.variables).await?;

    Ok(Json(resource(&actions::variables::read(&environment), &access)))
}

fn resource(text: &str, access: &ApiAccess) -> VariablesResource {
    VariablesResource::new(text, access.allows(TokenScope::Secrets))
}
