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
use crate::http::handlers::file_manager::{self, FileTarget};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::files::{self, FileError};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<DirectoryListing>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::list(server, query.file_path).await
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::create_file(user, server, "server.file_created", form).await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<FilePathQuery>,
) -> laravel::Result<Json<FileChanged>> {
    user.authorize(ServerPolicy::administer, &server).await?;

    file_manager::destroy(user, server, "server.file_deleted", query.file_path).await
}

impl FileTarget for Server {
    type Fs = CommandExecutor;

    async fn open(&self) -> laravel::Result<CommandExecutor> {
        files::connect(self).await.map_err(file_error)
    }

    fn error(error: FileError) -> laravel::Error {
        file_error(error)
    }

    async fn change<T, F>(
        self,
        user: User,
        action: &'static str,
        detail: String,
        operation: impl FnOnce(CommandExecutor) -> F + Send,
    ) -> laravel::Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, FileError>> + Send + 'static,
    {
        let executor = self.open().await?;
        // Spawned so leaving the page does not abandon a change halfway.
        let outcome = task::spawn(operation(executor)).await?;

        AuditRecorded::on(&user, action, &self)
            .outcome(detail, outcome.as_ref().err())
            .await;

        outcome.map_err(file_error)
    }
}
