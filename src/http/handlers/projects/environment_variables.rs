use laravel::auth::Authenticated;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::environments::{EnvironmentSecrets, SaveEnvironmentVariables};
use crate::http::handlers::projects;
use crate::models::{Environment, EnvironmentPolicy, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    environment: Environment,
) -> laravel::Result<Json<EnvironmentSecrets>> {
    let environment = Environment::query()
        .with(Environment::project)
        .find_or_fail(environment.id)
        .await?;
    user.authorize(EnvironmentPolicy::update, &environment).await?;

    Ok(Json(EnvironmentSecrets {
        env_vars: actions::variables::read(&environment),
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    environment: Environment,
    Valid(form): Valid<SaveEnvironmentVariables>,
) -> laravel::Result<Redirect> {
    let environment = Environment::query()
        .with(Environment::project)
        .find_or_fail(environment.id)
        .await?;
    user.authorize(EnvironmentPolicy::update, &environment).await?;
    let environment = actions::variables::replace(&user, environment.id, form.env_vars.as_deref()).await?;

    Ok(redirect!(projects::show, environment.project_id).with("status", "Environment variables saved."))
}
