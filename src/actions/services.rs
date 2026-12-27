//! Service changes, shared by every surface. Callers authorize the project or service first.

mod containers;
mod create;
mod definition;
mod update;
pub mod variables;

pub(crate) use containers::{CONTAINER_TIMEOUT, ContainerOperation, executor_for, operate, operate_container};
pub(crate) use containers::{host_unavailable, remote_failed, stack};
pub use containers::{restart, start, stop};
pub use create::{NewService, create};
pub(crate) use definition::{authorized_server, ensure_references_owned};
pub use update::{UpdatedService, replica_ceiling, update};

use laravel::cache;
use laravel::prelude::*;

use crate::actions::deployments::operation_lock;
use crate::actions::log_cleanup;
use crate::events::AuditRecorded;
use crate::jobs::SyncRoutes;
use crate::models::{Deployment, DeploymentStatus, Server, Service, ServiceDomain, ServiceStatus, User};
use crate::services::deploy::archive::forget;
use crate::services::deploy::remove_from_host;
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm;

/// The job that takes a routed service's files off `server` and its manager. A service without
/// domains had them cleared when the last one was removed.
async fn route_cleanup(service_id: u64, server: &Server) -> laravel::Result<Option<SyncRoutes>> {
    let routed = ServiceDomain::query()
        .filter(ServiceDomain::service_id.eq(service_id))
        .exists()
        .await?;
    Ok(routed.then_some(SyncRoutes {
        service_id,
        server_id: server.id,
    }))
}

/// Queues the removal of the route files a service left behind on the server it moved away from.
pub async fn forget_routes(service_id: u64, previous: u64) -> laravel::Result<()> {
    if let Some(server) = Server::find(previous).await?
        && let Some(job) = route_cleanup(service_id, &server).await?
    {
        job.dispatch().await?;
    }
    Ok(())
}

/// Takes the service off its host, then deletes it. The record stays whenever the host could not be
/// cleared, so nothing keeps running unlisted. `Err` is the reason to show; `Ok` holds warnings.
pub async fn delete(service: Service, remove_volumes: bool) -> laravel::Result<Result<Vec<String>, String>> {
    let busy = "A deployment or another operation is in progress. Cancel it or wait, then delete again.";

    let outcome = cache::lock(&operation_lock(service.id), 10.minutes())?
        .get(async || {
            let deployments = Deployment::query().filter(Deployment::service_id.eq(service.id));
            if deployments
                .filter(Deployment::status.is_in(DeploymentStatus::ACTIVE))
                .exists()
                .await?
            {
                return Ok(Err(busy.to_string()));
            }

            // A service that was never deployed has nothing on the host to reach for.
            let deployed = service.status != ServiceStatus::Idle
                || service.last_deployed_at.is_some()
                || Deployment::query()
                    .filter(Deployment::service_id.eq(service.id))
                    .exists()
                    .await?;
            let server = match service.server_id {
                Some(id) => Server::find(id).await?,
                None => None,
            };
            let mut warnings = Vec::new();
            if let Some(server) = server.as_ref().filter(|_| deployed) {
                let removed = async {
                    // A Swarm stack is removed from a manager, not from the worker the service names.
                    let control = match service.runs_on_cluster() {
                        true => swarm::resolve(server).await?.control,
                        false => server.clone(),
                    };
                    let executor = ServerExecutor::new(&control)?;
                    remove_from_host(&service, &executor, remove_volumes).await
                }
                .await;
                match removed {
                    Ok(found) => warnings = found,
                    Err(error) => return Ok(Err(error)),
                }
            }

            let route = match &server {
                Some(server) => route_cleanup(service.id, server).await?,
                None => None,
            };
            let logs = log_cleanup::service(service.id).await?;
            service.clone().delete().await?;
            log_cleanup::remove(logs).await;
            if let Some(archive) = &service.drop_archive_path {
                forget(archive).await;
            }
            if let Some(job) = route {
                job.dispatch().await?;
            }

            Ok(Ok(warnings))
        })
        .await?;

    Ok(outcome.unwrap_or_else(|| Err(busy.to_string())))
}

/// [`delete`], recorded against who asked for it.
pub async fn destroy(
    user: &User,
    service: Service,
    remove_volumes: bool,
) -> laravel::Result<Result<Vec<String>, String>> {
    let name = service.name.clone();
    let outcome = delete(service, remove_volumes).await?;
    if outcome.is_ok() {
        AuditRecorded::emit(user, "service.deleted", "deployments", "service", Some(&name), None).await;
    }
    Ok(outcome)
}
