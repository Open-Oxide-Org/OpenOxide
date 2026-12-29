//! Service changes, shared by every surface. Callers authorize the project or service first.

mod containers;
mod create;
mod definition;
mod delete;
mod update;
pub mod variables;

pub(crate) use containers::{CONTAINER_TIMEOUT, ContainerOperation, executor_for, operate, operate_container};
pub(crate) use containers::{host_unavailable, remote_failed, stack};
pub use containers::{restart, start, stop};
pub use create::{NewService, create};
pub(crate) use definition::{authorized_server, ensure_references_owned};
pub(crate) use delete::skipped_warning;
pub use delete::{DeleteMode, DeleteRefusal, Deleted, UnreachableHosts, delete, destroy};
pub use update::{UpdatedService, replica_ceiling, update};

use crate::jobs::SyncRoutes;
use crate::models::{Server, ServiceDomain};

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
