use laravel::auth::Authenticated;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::AuditRecorded;
use crate::http::dto::environments::{EnvironmentSecrets, SaveEnvironmentVariables};
use crate::http::handlers::projects;
use crate::models::{EnvKeyChanges, Environment, EnvironmentPolicy, User};
use crate::services::vault;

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
        env_vars: environment
            .env_vars_encrypted
            .as_ref()
            .map(|value| value.to_string())
            .unwrap_or_default(),
    }))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    environment: Environment,
    Valid(form): Valid<SaveEnvironmentVariables>,
) -> laravel::Result<Redirect> {
    let mut environment = Environment::query()
        .with(Environment::project)
        .find_or_fail(environment.id)
        .await?;
    user.authorize(EnvironmentPolicy::update, &environment).await?;
    if let Some(env_vars) = form.env_vars.as_deref()
        && let Err(error) = vault::check_references(user.id, env_vars).await
    {
        invalid!(env_vars => error);
    }

    let before = environment
        .env_vars_encrypted
        .as_ref()
        .map(|value| value.to_string())
        .unwrap_or_default();
    update!(environment {
        env_vars_encrypted: form.env_vars.as_deref(),
    })
    .await?;

    let keys = EnvKeyChanges::between(&before, form.env_vars.as_deref().unwrap_or_default());
    let metadata = keys.map(|keys| serde_json::json!(keys).to_string());
    let (action, category, resource) = ("environment.variables_updated", "deployments", "environment");
    let name = Some(environment.name.as_str());
    match metadata.as_deref() {
        Some(keys) => AuditRecorded::emit(&user, action, category, resource, name, Some(keys)).await,
        None => AuditRecorded::emit_changed(&user, action, category, resource, name, None, Vec::new()).await,
    }

    Ok(redirect!(projects::show, environment.project_id).with("status", "Environment variables saved."))
}
