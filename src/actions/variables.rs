//! An environment's shared variables. They are stored as one `.env` text, so every write takes the
//! environment's lock and reads the text afresh. Callers authorize the environment first.

use std::collections::BTreeMap;

use laravel::cache;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::{AuditRecorded, AuditResource};
use crate::models::{EnvKeyChanges, Environment, User};
use crate::services::deploy::EnvFile;
use crate::services::vault;

const ACTION: &str = "environment.variables_updated";

pub fn read(environment: &Environment) -> String {
    environment
        .env_vars_encrypted
        .as_ref()
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// Overwrites the whole text.
pub async fn replace(user: &User, environment_id: u64, env_vars: Option<&str>) -> laravel::Result<Environment> {
    check_references(user, env_vars.unwrap_or_default()).await?;
    let (environment, before) = locked(environment_id, async |mut environment| {
        let before = read(&environment);
        update!(environment {
            env_vars_encrypted: env_vars
        })
        .await?;
        Ok((environment, before))
    })
    .await?;

    record(user, &environment, &before).await;

    Ok(environment)
}

/// Sets the given variables, or removes those given `None`, and leaves every other line alone.
pub async fn patch(
    user: &User,
    environment_id: u64,
    changes: &BTreeMap<String, Option<String>>,
) -> laravel::Result<Environment> {
    // Only what this call brings in: a reference broken earlier must not block other keys.
    let added: String = changes
        .iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key}={value}\n")))
        .collect();
    check_references(user, &added).await?;

    let (environment, before) = locked(environment_id, async |mut environment| {
        let before = read(&environment);
        let after = match EnvFile::edit(&before, changes) {
            Ok(after) => after,
            Err(error) => invalid!(env_vars => error),
        };
        if after != before {
            update!(environment {
                env_vars_encrypted: Some(after.as_str())
            })
            .await?;
        }
        Ok((environment, before))
    })
    .await?;

    if read(&environment) != before {
        record(user, &environment, &before).await;
    }

    Ok(environment)
}

async fn locked<T>(
    environment_id: u64,
    write: impl AsyncFnOnce(Environment) -> laravel::Result<T>,
) -> laravel::Result<T> {
    cache::lock(&format!("environments.{environment_id}.variables"), 30.seconds())?
        .block(10.seconds())
        .get(async || write(Environment::find_or_fail(environment_id).await?).await)
        .await
}

async fn check_references(user: &User, env_vars: &str) -> laravel::Result<()> {
    if let Err(error) = vault::check_references(user.id, env_vars).await {
        invalid!(env_vars => error);
    }
    Ok(())
}

/// Names the variables that changed, never their values.
async fn record(user: &User, environment: &Environment, before: &str) {
    let keys = EnvKeyChanges::between(before, &read(environment));
    let metadata = keys.map(|keys| serde_json::json!(keys).to_string());
    let name = Some(environment.name.as_str());
    match metadata.as_deref() {
        Some(keys) => {
            AuditRecorded::on(user, ACTION, (AuditResource::Environment, name))
                .detail(keys)
                .await
        }
        None => {
            AuditRecorded::on(user, ACTION, (AuditResource::Environment, name))
                .changes(Vec::new())
                .await
        }
    }
}
