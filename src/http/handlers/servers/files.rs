//! The server file manager. Root on the whole filesystem, so every endpoint is for those who
//! administer the server, and every change is audited. File content is never recorded.

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use laravel::task;
use os::exec::CommandExecutor;
use std::future::Future;

use crate::events::AuditRecorded;
use crate::http::dto::files::{DirectoryListing, FileChanged, FilePathQuery, StoreEntry, file_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files::{self, FileError};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<DirectoryListing>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let path = RemotePath::parse(query.file_path.as_deref().unwrap_or("/")).map_err(file_error)?;
    let executor = files::connect(&server).await.map_err(file_error)?;
    let listing = files::list(&executor, &path).await.map_err(file_error)?;

    Ok(Json(listing.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let directory = RemotePath::parse(&form.directory_path).map_err(file_error)?;
    let name = EntryName::parse(&form.file_name).map_err(file_error)?;
    let path = directory.join(&name).as_str().to_owned();
    change(
        user,
        server,
        "server.file_created",
        path.clone(),
        |executor| async move { files::create_file(&executor, &directory, &name).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    let target = RemotePath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(file_error)?;
    target.ensure_removable().map_err(file_error)?;
    let path = target.as_str().to_owned();
    change(
        user,
        server,
        "server.file_deleted",
        path.clone(),
        |executor| async move { files::remove(&executor, &target).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}

/// Runs one change and records it, whether or not the host carried it out.
pub(super) async fn change<T, F>(
    user: User,
    server: Server,
    action: &str,
    detail: String,
    operation: impl FnOnce(CommandExecutor) -> F,
) -> laravel::Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T, FileError>> + Send + 'static,
{
    let executor = files::connect(&server).await.map_err(file_error)?;
    // Spawned so leaving the page does not abandon a change halfway.
    let outcome = task::spawn(operation(executor)).await?;

    let detail = match &outcome {
        Ok(_) => detail,
        Err(error) => format!("{detail} (failed: {error})"),
    };
    let detail: String = detail.chars().take(500).collect();
    AuditRecorded::emit(
        &user,
        action,
        "infrastructure",
        "server",
        Some(&server.name),
        Some(&detail),
    )
    .await;

    outcome.map_err(file_error)
}
