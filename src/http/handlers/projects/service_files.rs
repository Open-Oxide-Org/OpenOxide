//! The file manager of a service's containers. Root inside the container, so every endpoint is for
//! those who administer the server it runs on, and every change is audited.

use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;
use laravel::task;
use laravel::validation::invalid;
use std::future::Future;

use super::services::resolve_terminal_container;
use crate::events::{AuditRecorded, AuditResource};
use crate::http::dto::errors::ApiError;
use crate::http::dto::files::{
    ContainerFileQuery, DirectoryListing, FileChanged, StoreEntry, container_error, container_file_error,
};
use crate::http::handlers::file_manager::{self, FileTarget};
use crate::models::{Server, ServerPolicy, Service, ServiceKind, ServicePolicy, User};
use crate::services::deploy::compose_service_names;
use crate::services::deploy::swarm::task_location::{LocationError, runs_tasks, task_location};
use crate::services::server::container_files::ContainerFs;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::files::{self, FileError};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
) -> laravel::Result<Json<DirectoryListing>> {
    let target = target(&user, service, &query).await?;

    file_manager::list(target, query.file_path).await
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    Valid(form): Valid<StoreEntry>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, service, &query).await?;

    file_manager::create_file(user, target, "service.file_created", form).await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
) -> laravel::Result<Json<FileChanged>> {
    let target = target(&user, service, &query).await?;

    file_manager::destroy(user, target, "service.file_deleted", query.file_path).await
}

/// The container a request is about, and the server whose Docker runs it.
pub(super) struct Target {
    service_name: String,
    server: Server,
    container: String,
}

pub(super) async fn target(user: &User, service: Service, query: &ContainerFileQuery) -> laravel::Result<Target> {
    let service = Service::query()
        .with((Service::project, Service::server))
        .find_or_fail(service.id)
        .await?;
    user.authorize(ServicePolicy::update, &service).await?;
    let server = service
        .server
        .try_loaded()
        .and_then(|server| server.as_ref())
        .ok_or_else(|| conflict("host_unavailable", "Service has no server assigned."))?;
    user.authorize(ServerPolicy::administer, server).await?;

    let component = query.service_name.as_deref().filter(|name| !name.is_empty());
    if let Some(name) = component {
        check_component(&service, name)?;
    }
    let task_id = query.task_id.as_deref().filter(|id| !id.is_empty());
    if task_id.is_some_and(|id| !id.chars().all(|c| c.is_ascii_alphanumeric())) {
        invalid!(task_id => "Invalid task id.");
    }

    let (server, container) = if runs_tasks(&service) {
        task_container(user, &service, server, component, task_id).await?
    } else {
        let executor = ServerExecutor::new(server).map_err(unreachable)?;
        let container = resolve_terminal_container(&service, component, &executor).await?;
        (server.clone(), container)
    };

    Ok(Target {
        service_name: service.name,
        server,
        container,
    })
}

/// A compose file kept in a repository is not at hand, so its names are only checked for shape;
/// `docker compose ps` has the final say.
fn check_component(service: &Service, name: &str) -> laravel::Result<()> {
    if service.kind != ServiceKind::Compose {
        invalid!(service_name => "Only compose stacks have services to choose from.");
    }
    let declared = compose_service_names(service.compose_yaml.as_deref().unwrap_or_default());
    let known = if declared.is_empty() {
        !name.starts_with('-') && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    } else {
        declared.iter().any(|declared| declared == name)
    };
    if !known {
        invalid!(service_name => "This stack's compose file has no such service.");
    }
    Ok(())
}

/// A Swarm task runs on one node, which may not be the server the service names.
async fn task_container(
    user: &User,
    service: &Service,
    server: &Server,
    component: Option<&str>,
    task_id: Option<&str>,
) -> laravel::Result<(Server, String)> {
    let not_running = || conflict("container_not_running", "No running task of this service was found.");
    let location = task_location(service, server, component, task_id)
        .await
        .map_err(|error| match error {
            LocationError::NotRunning => not_running(),
            LocationError::Unregistered(node) => conflict(
                "node_not_registered",
                &format!("Add node {node} as a server to browse its containers."),
            ),
            LocationError::Unavailable(error) | LocationError::Remote(error) => unreachable(error),
        })?;
    let node = location.server.clone();
    user.authorize(ServerPolicy::administer, &node).await?;

    let executor = ServerExecutor::new(&node).map_err(unreachable)?;
    let container = location
        .container(&executor, service)
        .await
        .map_err(unreachable)?
        .ok_or_else(not_running)?;
    Ok((node, container))
}

fn conflict(code: &'static str, message: &str) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, code, message)
}

fn unreachable(message: String) -> laravel::Error {
    ApiError::response(StatusCode::BAD_GATEWAY, "server_unreachable", message)
}

impl FileTarget for Target {
    type Fs = ContainerFs;

    async fn open(&self) -> laravel::Result<ContainerFs> {
        let executor = files::connect(&self.server).await.map_err(container_file_error)?;
        ContainerFs::open(executor, self.container.clone())
            .await
            .map_err(container_error)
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
        let fs = self.open().await?;
        // Spawned so leaving the page does not abandon a change halfway.
        let outcome = task::spawn(operation(fs)).await?;

        let subject = format!("{}:{detail}", self.container);
        AuditRecorded::on(&user, action, (AuditResource::Service, &self.service_name))
            .outcome(subject, outcome.as_ref().err())
            .await;

        outcome.map_err(container_file_error)
    }
}
