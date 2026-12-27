pub mod file_contents;
pub mod file_directories;
pub mod file_downloads;
pub mod file_renames;
pub mod file_uploads;
pub mod files;

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::inertia::{self, Page, props};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::destinations::{StoreDestination, TestDestinationInput, UpdateDestination};
use crate::models::{Destination, User, Workspace};

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let destinations = Destination::query()
        .filter(crate::in_workspace!(Destination, scope))
        .order_by(Destination::id.desc())
        .get()
        .await?;

    Ok(inertia::render(
        "Destinations",
        props! {
            keyedIds => destinations.iter().filter(|d| d.passphrase().is_some()).map(|d| d.id).collect::<Vec<_>>(),
            destinations => destinations,
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreDestination>,
) -> laravel::Result<Redirect> {
    actions::destinations::create(&user, &form).await?;

    Ok(redirect!(index).with("status", "S3 Storage Destination added successfully."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
    Valid(form): Valid<UpdateDestination>,
) -> laravel::Result<Redirect> {
    actions::destinations::update(&user, destination, &form).await?;

    Ok(redirect!(index).with("status", "S3 Storage Destination updated."))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, destination: Destination) -> laravel::Result<Redirect> {
    let message = match actions::destinations::delete(&user, destination).await? {
        Ok(()) => "S3 Storage Destination deleted.".to_string(),
        Err(conflict) => format!("Delete failed: {conflict}"),
    };

    Ok(redirect!(index).with("status", message))
}

pub async fn test_raw(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<TestDestinationInput>,
) -> laravel::Result<Json<ConnectionTest>> {
    Ok(Json(actions::destinations::test(&user, form).await?))
}

pub async fn test_saved(
    Authenticated(user): Authenticated<User>,
    destination: Destination,
) -> laravel::Result<Json<ConnectionTest>> {
    Ok(Json(actions::destinations::test_saved(&user, destination).await?))
}
