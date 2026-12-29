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
use crate::http::handlers::file_manager::{self, FileTarget};
use crate::models::{Server, User};
use crate::services::server::container_files::ContainerFs;
use crate::services::server::docker::{self, DockerObjectId, containers};
use crate::services::server::files::{self, FileError};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<DirectoryListing>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::list(target, query.file_path).await
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::create_file(user, target, "server.container_file_created", form).await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, server_id, &container).await?;

    file_manager::destroy(user, target, "server.container_file_deleted", query.file_path).await
}

/// A container Docker reported on a server the user administers.
pub(super) struct Target {
    server: Server,
    id: DockerObjectId,
    name: String,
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

impl FileTarget for Target {
    type Fs = ContainerFs;

    async fn open(&self) -> laravel::Result<ContainerFs> {
        let executor = files::connect(&self.server).await.map_err(container_file_error)?;
        ContainerFs::open(executor, self.id.as_str().to_owned())
            .await
            .map_err(server_container_error)
    }

    fn error(error: FileError) -> laravel::Error {
        container_file_error(error)
    }

    async fn change<T, F>(
        self,
        user: User,
        action: &'static str,
        detail: String,
        operation: impl FnOnce(ContainerFs) -> F + Send,
    ) -> laravel::Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, FileError>> + Send + 'static,
    {
        let changed = operation(self.open().await?);
        // Detached so leaving the page neither abandons a change halfway nor loses its record.
        detached(async move {
            let outcome = changed.await;
            let error = outcome.as_ref().err().map(ToString::to_string);
            let subject = format!("{}:{detail}", self.name);
            record(&user, &self.server, action, &subject, error).await;
            outcome.map_err(container_file_error)
        })
        .await?
    }
}
