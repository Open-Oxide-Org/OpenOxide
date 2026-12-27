//! The file manager of any container on a server, whoever owns it. The operations and shapes are
//! those of the server file manager; every change is audited against the server.

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use std::future::Future;

use axum::extract::Path;

use super::{administered, detached, record};
use crate::http::dto::docker::docker_error;
use crate::http::dto::files::{
    DirectoryListing, FileChanged, FilePathQuery, StoreEntry, container_file_error, server_container_error,
};
use crate::models::{Server, User};
use crate::services::server::container_files::ContainerFs;
use crate::services::server::docker::{self, DockerObjectId, containers};
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files::{self, FileError};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<DirectoryListing>> {
    let target = target(&user, server_id, &container).await?;

    let path = RemotePath::parse(query.file_path.as_deref().unwrap_or("/")).map_err(container_file_error)?;
    let fs = target.open().await?;
    let listing = files::list(&fs, &path).await.map_err(container_file_error)?;

    Ok(Json(listing.into()))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    let directory = RemotePath::parse(&form.directory_path).map_err(container_file_error)?;
    let name = EntryName::parse(&form.file_name).map_err(container_file_error)?;
    let path = directory.join(&name).as_str().to_owned();
    change(
        user,
        target,
        "server.container_file_created",
        path.clone(),
        |fs| async move { files::create_file(&fs, &directory, &name).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    let doomed = RemotePath::parse(query.file_path.as_deref().unwrap_or_default()).map_err(container_file_error)?;
    doomed.ensure_removable().map_err(container_file_error)?;
    let path = doomed.as_str().to_owned();
    change(
        user,
        target,
        "server.container_file_deleted",
        path.clone(),
        |fs| async move { files::remove(&fs, &doomed).await },
    )
    .await?;

    Ok(Json(FileChanged { path }))
}

/// A container Docker reported on a server the user administers.
pub(super) struct Target {
    server: Server,
    id: DockerObjectId,
    name: String,
}

impl Target {
    pub(super) async fn open(&self) -> laravel::Result<ContainerFs> {
        let executor = files::connect(&self.server).await.map_err(container_file_error)?;
        ContainerFs::open(executor, self.id.as_str().to_owned())
            .await
            .map_err(server_container_error)
    }
}

pub(super) async fn target(user: &User, server_id: u64, container: &str) -> laravel::Result<Target> {
    let server = administered(user, server_id).await?;
    let id = DockerObjectId::parse(container).map_err(docker_error)?;
    let docker = docker::cli(&server, docker::LIST_TIMEOUT).map_err(docker_error)?;
    let found = containers::find(&server, &docker, &id).await.map_err(docker_error)?;
    Ok(Target {
        server,
        id: found.id,
        name: found.name,
    })
}

/// Runs one change and records it, whether or not the container carried it out.
pub(super) async fn change<T, F>(
    user: User,
    target: Target,
    action: &'static str,
    detail: String,
    operation: impl FnOnce(ContainerFs) -> F,
) -> laravel::Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T, FileError>> + Send + 'static,
{
    let changed = operation(target.open().await?);
    // Detached so leaving the page neither abandons a change halfway nor loses its record.
    detached(async move {
        let outcome = changed.await;
        let error = outcome.as_ref().err().map(ToString::to_string);
        let subject = format!("{}:{detail}", target.name);
        record(&user, &target.server, action, &subject, error).await;
        outcome.map_err(container_file_error)
    })
    .await?
}
