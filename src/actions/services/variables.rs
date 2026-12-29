//! A service's variables. They are stored as one `.env` text, so every write takes the service's
//! lock and reads the text afresh. Callers authorize the service first.

use std::collections::BTreeMap;

use laravel::cache;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::events::{AuditRecorded, AuditResource};
use crate::models::{EnvKeyChanges, Service, User};
use crate::services::deploy::EnvFile;
use crate::services::vault;

const ACTION: &str = "service.variables_updated";

pub fn read(service: &Service) -> String {
    service
        .env_vars_encrypted
        .as_ref()
        .map(|value| value.to_string())
        .unwrap_or_default()
}

/// Overwrites the whole text.
pub async fn replace(user: &User, service_id: u64, env_vars: Option<&str>) -> laravel::Result<Service> {
    check_references(user, env_vars.unwrap_or_default()).await?;
    let (service, before) = locked(service_id, async || {
        let mut service = Service::find_or_fail(service_id).await?;
        let before = read(&service);
        update!(service {
            env_vars_encrypted: env_vars
        })
        .await?;
        Ok((service, before))
    })
    .await?;

    record(user, &service, &before).await;

    Ok(service)
}

/// Sets the given variables, or removes those given `None`, and leaves every other line alone.
pub async fn patch(
    user: &User,
    service_id: u64,
    changes: &BTreeMap<String, Option<String>>,
) -> laravel::Result<Service> {
    // Only what this call brings in: a reference broken earlier must not block other keys.
    let added: String = changes
        .iter()
        .filter_map(|(key, value)| value.as_ref().map(|value| format!("{key}={value}\n")))
        .collect();
    check_references(user, &added).await?;

    let (service, before) = locked(service_id, async || {
        let mut service = Service::find_or_fail(service_id).await?;
        let before = read(&service);
        let after = match EnvFile::edit(&before, changes) {
            Ok(after) => after,
            Err(error) => invalid!(env_vars => error),
        };
        if after != before {
            update!(service {
                env_vars_encrypted: Some(after.as_str())
            })
            .await?;
        }
        Ok((service, before))
    })
    .await?;

    if read(&service) != before {
        record(user, &service, &before).await;
    }

    Ok(service)
}

/// Runs `write` while holding the lock every write of the service's variables takes.
pub(super) async fn locked<T>(service_id: u64, write: impl AsyncFnOnce() -> laravel::Result<T>) -> laravel::Result<T> {
    cache::lock(&format!("services.{service_id}.variables"), 30.seconds())?
        .block(10.seconds())
        .get(async || write().await)
        .await
}

async fn check_references(user: &User, env_vars: &str) -> laravel::Result<()> {
    if let Err(error) = vault::check_references(user.id, env_vars).await {
        invalid!(env_vars => error);
    }
    Ok(())
}

/// Names the variables that changed, never their values.
async fn record(user: &User, service: &Service, before: &str) {
    let keys = EnvKeyChanges::between(before, &read(service));
    let metadata = keys.map(|keys| serde_json::json!(keys).to_string());
    let name = Some(service.name.as_str());
    match metadata.as_deref() {
        Some(keys) => {
            AuditRecorded::on(user, ACTION, (AuditResource::Service, name))
                .detail(keys)
                .await
        }
        None => {
            AuditRecorded::on(user, ACTION, (AuditResource::Service, name))
                .changes(Vec::new())
                .await
        }
    }
}
