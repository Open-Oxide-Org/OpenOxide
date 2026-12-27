use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::registries::{StoreRegistry, TestRegistryInput, UpdateRegistry};
use crate::models::{Registry, Server, User, Workspace};
use crate::services::server;

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    server::local::ensure(&user).await?;

    let (registries, servers) = tokio::try_join!(
        Registry::query()
            .filter(crate::in_workspace!(Registry, scope))
            .order_by(Registry::id.desc())
            .get(),
        Server::query()
            .filter(crate::workspace_servers!(scope))
            .order_by(Server::name.asc())
            .get(),
    )?;

    Ok(inertia::render(
        "Registry",
        props! {
            registries => registries,
            servers => servers,
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreRegistry>,
) -> laravel::Result<Redirect> {
    actions::registries::create(&user, &form).await?;

    Ok(redirect!(index).with("status", "Registry added successfully."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    registry: Registry,
    Valid(form): Valid<UpdateRegistry>,
) -> laravel::Result<Redirect> {
    actions::registries::update(&user, registry, &form).await?;

    Ok(redirect!(index).with("status", "Registry updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, registry: Registry) -> laravel::Result<Redirect> {
    let message = match actions::registries::delete(&user, registry).await? {
        Ok(()) => "Registry deleted.".to_string(),
        Err(conflict) => format!("Delete failed: {conflict}"),
    };

    Ok(redirect!(index).with("status", message))
}

pub async fn test_raw(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<TestRegistryInput>,
) -> laravel::Result<Json<ConnectionTest>> {
    Ok(Json(actions::registries::test(&user, form).await?))
}

pub async fn test_saved(
    Authenticated(user): Authenticated<User>,
    registry: Registry,
) -> laravel::Result<Json<ConnectionTest>> {
    Ok(Json(actions::registries::test_saved(&user, registry).await?))
}
