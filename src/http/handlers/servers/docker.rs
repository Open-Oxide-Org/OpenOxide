//! Docker on a server. Inspect reports and logs carry secrets and every change is root on the host,
//! so each endpoint is for those who administer the server.

pub mod container_file_contents;
pub mod container_file_directories;
pub mod container_file_downloads;
pub mod container_file_renames;
pub mod container_file_uploads;
pub mod container_files;
pub mod container_logs;
pub mod container_operations;
pub mod container_stats;
pub mod container_terminals;
pub mod containers;
pub mod image_prunes;
pub mod images;
pub mod network_connections;
pub mod network_prunes;
pub mod networks;
pub mod swarm;
pub mod usage;
pub mod volume_prunes;
pub mod volumes;

use std::future::Future;

use laravel::http::Json;
use laravel::http::middleware::{Throttle, Timeout};
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::docker::{DockerChanged, PrunableResource, PrunePreview, PruneResult, RunPrune, docker_error};
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::docker::{DockerFailure, prune};

/// Every Docker route, registered inside the signed-in web group.
pub fn routes(route: &mut Router) {
    let limit = || Throttle::per_minute(60).bucket("docker-control");
    let change = || Timeout::after(2.minutes());
    let pull = || Timeout::after(30.minutes());
    let prune = || Timeout::after(5.minutes());

    route.get("/servers/{server}/docker/containers", containers::index);
    route.get("/servers/{server}/docker/containers/{container}", containers::show);
    route
        .delete("/servers/{server}/docker/containers/{container}", containers::destroy)
        .middleware(limit())
        .middleware(change());
    route
        .post(
            "/servers/{server}/docker/containers/{container}/operations",
            container_operations::store,
        )
        .middleware(limit())
        .middleware(change());
    route.get(
        "/servers/{server}/docker/containers/{container}/logs",
        container_logs::show,
    );
    route
        .post(
            "/servers/{server}/docker/containers/{container}/terminal",
            container_terminals::store,
        )
        .middleware(limit());
    route.get("/servers/{server}/docker/container-stats", container_stats::index);

    route.get("/servers/{server}/docker/swarm", swarm::show);
    route.get(
        "/servers/{server}/docker/swarm/services/{service}/tasks",
        swarm::tasks::index,
    );
    route.get(
        "/servers/{server}/docker/swarm/services/{service}/logs",
        swarm::logs::show,
    );

    route.get("/servers/{server}/docker/images", images::index);
    route
        .post("/servers/{server}/docker/images", images::store)
        .middleware(limit())
        .middleware(pull());
    route
        .get("/servers/{server}/docker/images/prunes", image_prunes::show)
        .middleware(prune());
    route
        .post("/servers/{server}/docker/images/prunes", image_prunes::store)
        .middleware(limit())
        .middleware(prune());
    route.get("/servers/{server}/docker/images/{image}", images::show);
    route
        .delete("/servers/{server}/docker/images/{image}", images::destroy)
        .middleware(limit())
        .middleware(change());

    route.get("/servers/{server}/docker/volumes", volumes::index);
    route
        .post("/servers/{server}/docker/volumes", volumes::store)
        .middleware(limit())
        .middleware(change());
    route
        .get("/servers/{server}/docker/volumes/prunes", volume_prunes::show)
        .middleware(prune());
    route
        .post("/servers/{server}/docker/volumes/prunes", volume_prunes::store)
        .middleware(limit())
        .middleware(prune());
    route.get("/servers/{server}/docker/volumes/{volume}", volumes::show);
    route
        .delete("/servers/{server}/docker/volumes/{volume}", volumes::destroy)
        .middleware(limit())
        .middleware(change());
    route
        .get("/servers/{server}/docker/usage", usage::show)
        .middleware(Timeout::after(2.minutes()));

    route.get("/servers/{server}/docker/networks", networks::index);
    route
        .post("/servers/{server}/docker/networks", networks::store)
        .middleware(limit())
        .middleware(change());
    route
        .get("/servers/{server}/docker/networks/prunes", network_prunes::show)
        .middleware(prune());
    route
        .post("/servers/{server}/docker/networks/prunes", network_prunes::store)
        .middleware(limit())
        .middleware(prune());
    route.get("/servers/{server}/docker/networks/{network}", networks::show);
    route
        .delete("/servers/{server}/docker/networks/{network}", networks::destroy)
        .middleware(limit())
        .middleware(change());
    route
        .post(
            "/servers/{server}/docker/networks/{network}/connections",
            network_connections::store,
        )
        .middleware(limit())
        .middleware(change());
    route
        .delete(
            "/servers/{server}/docker/networks/{network}/connections/{container}",
            network_connections::destroy,
        )
        .middleware(limit())
        .middleware(change());
}

/// The server, for someone who administers it.
pub(super) async fn administered(user: &User, server_id: u64) -> laravel::Result<Server> {
    let server = Server::query().find_or_fail(server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;
    Ok(server)
}

/// Records a change, whether or not the host carried it out.
pub(super) async fn record(user: &User, server: &Server, action: &str, subject: &str, error: Option<String>) {
    AuditRecorded::on(user, action, server).outcome(subject, error).await;
}

/// Runs a change detached, records how it went and answers with its message. `change` yields the
/// audit subject along with its outcome.
pub(super) async fn audited(
    user: User,
    server: Server,
    action: &'static str,
    change: impl Future<Output = (String, Result<String, DockerFailure>)> + Send + 'static,
) -> laravel::Result<Json<DockerChanged>> {
    detached(async move {
        let (subject, changed) = change.await;
        let error = changed.as_ref().err().map(ToString::to_string);
        record(&user, &server, action, &subject, error).await;
        let message = changed.map_err(docker_error)?;
        Ok(Json(DockerChanged { message }))
    })
    .await?
}

async fn preview_prune(user: &User, server_id: u64, resource: PrunableResource) -> laravel::Result<Json<PrunePreview>> {
    let server = administered(user, server_id).await?;
    let preview = prune::preview(&server, resource).await;
    Ok(Json(preview.map_err(docker_error)?))
}

async fn run_prune(
    user: User,
    server_id: u64,
    resource: PrunableResource,
    action: &'static str,
    form: RunPrune,
) -> laravel::Result<Json<PruneResult>> {
    let server = administered(&user, server_id).await?;
    detached(async move {
        let pruned = prune::run(&server, resource, &form.ids).await;
        let (subject, error) = match &pruned {
            Ok(result) => (result.summary(), None),
            Err(failure) => (form.ids.join(", "), Some(failure.to_string())),
        };
        record(&user, &server, action, &subject, error).await;
        Ok(Json(pruned.map_err(docker_error)?))
    })
    .await?
}

/// Runs a change to completion even if the page that asked for it is left.
pub(super) async fn detached<T: Send + 'static>(
    change: impl Future<Output = T> + Send + 'static,
) -> laravel::Result<T> {
    Ok(laravel::task::spawn(change).await?)
}
