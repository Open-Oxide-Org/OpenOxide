//! Registry operations shared by the dashboard and the API, each authorized and audited here.

use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::actions::servers::{Conflict, ensure_usable, find_usable};
use crate::events::AuditRecorded;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::registries::{StoreRegistry, TestRegistryInput, UpdateRegistry};
use crate::models::{AuditChange, Registry, RegistryPolicy, Service, User, Workspace};
use crate::services::deploy::RegistryLogin;
use crate::services::registry;

pub async fn create(user: &User, form: &StoreRegistry) -> laravel::Result<Registry> {
    let workspace = Workspace::active(user).await?;
    ensure_usable(user, Some(workspace.id()), form.server_id).await?;

    let name = form.name.as_str();
    let registry = create!(Registry {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        server_id: form.server_id,
        name: name,
        registry_url: &form.registry_url,
        username: &form.username,
        password: form.password.trim(),
    })
    .await?;

    AuditRecorded::emit(
        user,
        "registry.created",
        "infrastructure",
        "registry",
        Some(&form.name),
        None,
    )
    .await;

    Ok(registry)
}

pub async fn update(user: &User, mut registry: Registry, form: &UpdateRegistry) -> laravel::Result<Registry> {
    user.authorize(RegistryPolicy::update, &registry).await?;
    let server_id = match form.server_id.present() {
        Some(sent) => {
            // An unchanged choice is not checked again, so an older record stays editable.
            if *sent != registry.server_id {
                ensure_usable(user, registry.workspace_id, *sent).await?;
            }
            *sent
        }
        None => registry.server_id,
    };
    let name = form.name.present().cloned().unwrap_or_else(|| registry.name.clone());
    let registry_url = form
        .registry_url
        .present()
        .cloned()
        .unwrap_or_else(|| registry.registry_url.clone());
    let username = form
        .username
        .present()
        .cloned()
        .unwrap_or_else(|| registry.username.clone());
    let password = form
        .password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| registry.password.to_string());

    let before = registry.clone();
    update!(registry {
        server_id: server_id,
        name: &name,
        registry_url: &registry_url,
        username: username,
        password: &password,
        last_test_status: None::<String>,
        last_tested_at: None::<laravel::time::Timestamp>,
    })
    .await?;

    AuditRecorded::emit_changed(
        user,
        "registry.updated",
        "infrastructure",
        "registry",
        Some(&registry.name),
        None,
        AuditChange::between(&before, &registry).await,
    )
    .await;

    Ok(registry)
}

pub async fn delete(user: &User, registry: Registry) -> laravel::Result<Result<(), Conflict>> {
    user.authorize(RegistryPolicy::delete, &registry).await?;
    let services = Service::query()
        .filter(Service::registry_id.eq(Some(registry.id)))
        .count()
        .await?;
    if services > 0 {
        let message = format!("{services} service(s) pull from this registry.");
        return Ok(Err(Conflict::new("registry_in_use", message)));
    }
    let name = registry.name.clone();
    registry.delete().await?;

    AuditRecorded::emit(
        user,
        "registry.deleted",
        "infrastructure",
        "registry",
        Some(&name),
        None,
    )
    .await;

    Ok(Ok(()))
}

/// Tests settings that may not be saved yet.
pub async fn test(user: &User, form: TestRegistryInput) -> laravel::Result<ConnectionTest> {
    let workspace = Workspace::active(user).await?;
    let scope = workspace.scope();
    ensure_usable(user, Some(workspace.id()), form.server_id).await?;
    let password = match form.password.filter(|password| !password.trim().is_empty()) {
        Some(sent) => sent,
        None => match form.id {
            Some(id) => Registry::query()
                .filter(Registry::id.eq(id) & crate::in_workspace!(Registry, scope))
                .first_or_fail()
                .await?
                .password
                .to_string(),
            None => invalid!(password => "The password is required."),
        },
    };

    let outcome = check(
        user,
        Some(workspace.id()),
        form.server_id,
        &form.registry_url,
        &form.username,
        password.trim(),
    )
    .await?;

    Ok(outcome.into())
}

/// Tests the stored settings and records the outcome.
pub async fn test_saved(user: &User, mut registry: Registry) -> laravel::Result<ConnectionTest> {
    user.authorize(RegistryPolicy::update, &registry).await?;

    let password = registry.password.to_string();
    let result = if password.is_empty() {
        ConnectionTest::failed("Stored password is empty. Edit the registry to re-save it.")
    } else {
        check(
            user,
            registry.workspace_id,
            registry.server_id,
            &registry.registry_url,
            &registry.username,
            &password,
        )
        .await?
        .into()
    };
    update!(registry {
        last_test_status: Some(result.status()),
        last_tested_at: Some(laravel::now()),
    })
    .await?;

    Ok(result)
}

/// Tests from the registry's server when it names one, otherwise from the panel.
async fn check(
    user: &User,
    workspace_id: Option<u64>,
    server_id: Option<u64>,
    registry_url: &str,
    username: &str,
    password: &str,
) -> laravel::Result<Result<String, String>> {
    let Some(server_id) = server_id else {
        return Ok(registry::probe_registry(registry_url, username, password).await);
    };
    let Some(server) = find_usable(user, workspace_id, server_id).await? else {
        return Ok(Err(
            "The registry's server no longer exists. Edit the registry to choose another.".to_string(),
        ));
    };
    let login = RegistryLogin::new(registry_url, username, password);
    Ok(registry::sign_in_from(&server, &login).await)
}
