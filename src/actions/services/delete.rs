//! Deleting a service: its host is cleared first, unless a forced delete finds it unreachable.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use laravel::cache;
use laravel::prelude::*;
use os::exec::ExecError;
use serde_json::json;

use super::route_cleanup;
use crate::actions::deployments::operation_lock;
use crate::actions::log_cleanup;
use crate::events::{AuditRecorded, AuditResource};
use crate::models::{Deployment, DeploymentStatus, Server, Service, ServiceStatus, User};
use crate::services::deploy::archive::forget;
use crate::services::deploy::remove_from_host;
use crate::services::server::executor::ServerExecutor;
use crate::services::swarm;

/// How long a host has to answer before a delete treats it as unreachable.
const REACH_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteMode {
    /// The record stays unless the host was cleared.
    HostCleanup,
    /// The caller asked for it: a host that cannot be reached is left as it is. One that answers
    /// is still cleared first.
    ForcePanelOnly,
}

impl DeleteMode {
    pub fn from_force(force: bool) -> Self {
        match force {
            true => Self::ForcePanelOnly,
            false => Self::HostCleanup,
        }
    }
}

/// Why the service was kept.
#[derive(Debug)]
pub enum DeleteRefusal {
    Busy,
    HostUnreachable { server: String, error: String },
    CleanupFailed(String),
}

impl DeleteRefusal {
    /// The API error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::HostUnreachable { .. } => "host_unreachable",
            Self::Busy | Self::CleanupFailed(_) => "delete_failed",
        }
    }
}

impl fmt::Display for DeleteRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => {
                f.write_str("A deployment or another operation is in progress. Cancel it or wait, then delete again.")
            }
            Self::HostUnreachable { server, error } => write!(
                f,
                "Server {server} is unreachable, so host cleanup could not run and nothing was deleted: {error}"
            ),
            Self::CleanupFailed(reason) => f.write_str(reason),
        }
    }
}

#[derive(Debug, Default)]
pub struct Deleted {
    pub warnings: Vec<String>,
    /// The unreachable server a forced delete left uncleared.
    pub skipped_host: Option<String>,
}

/// Servers already found unreachable, so deleting many services waits on each only once.
#[derive(Default)]
pub struct UnreachableHosts(HashMap<u64, String>);

/// The executor that can clear the service's host, once the host has answered.
async fn answering_host(service: &Service, server: &Server) -> Result<ServerExecutor, String> {
    let reach = async {
        // A Swarm stack is removed from a manager, not from the worker the service names.
        let control = match service.runs_on_cluster() {
            true => swarm::resolve(server).await?.control,
            false => server.clone(),
        };
        let executor = ServerExecutor::new(&control)?;
        match executor.docker(REACH_TIMEOUT).system().version().await {
            // A host that answers, even with an error or with output nobody can read, is reachable.
            Ok(_) | Err(ExecError::CommandFailed { .. } | ExecError::Json(_) | ExecError::InvalidData(_)) => {
                Ok(executor)
            }
            Err(error) => Err(error.to_string()),
        }
    };
    tokio::time::timeout(REACH_TIMEOUT, reach)
        .await
        .unwrap_or_else(|_| Err(format!("no answer within {}s", REACH_TIMEOUT.as_secs())))
}

/// Takes the service off its host, then deletes it. The record stays whenever the host could not be
/// cleared, so nothing keeps running unlisted without the caller forcing it.
pub async fn delete(
    service: Service,
    remove_volumes: bool,
    mode: DeleteMode,
    unreachable: &mut UnreachableHosts,
) -> laravel::Result<Result<Deleted, DeleteRefusal>> {
    let outcome = cache::lock(&operation_lock(service.id), 10.minutes())?
        .get(async || {
            let deployments = Deployment::query().filter(Deployment::service_id.eq(service.id));
            if deployments
                .filter(Deployment::status.is_in(DeploymentStatus::ACTIVE))
                .exists()
                .await?
            {
                return Ok(Err(DeleteRefusal::Busy));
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
            let mut deleted = Deleted::default();
            if let Some(server) = server.as_ref().filter(|_| deployed) {
                let host = match unreachable.0.get(&server.id) {
                    Some(error) => Err(error.clone()),
                    None => answering_host(&service, server).await,
                };
                match host {
                    Ok(executor) => match remove_from_host(&service, &executor, remove_volumes).await {
                        Ok(warnings) => deleted.warnings = warnings,
                        Err(error) => return Ok(Err(DeleteRefusal::CleanupFailed(error))),
                    },
                    Err(error) => {
                        unreachable.0.insert(server.id, error.clone());
                        if mode == DeleteMode::HostCleanup {
                            return Ok(Err(DeleteRefusal::HostUnreachable {
                                server: server.name.clone(),
                                error,
                            }));
                        }
                        deleted.skipped_host = Some(server.name.clone());
                    }
                }
            }

            let route = match &server {
                Some(server) if deleted.skipped_host.is_none() => route_cleanup(service.id, server).await?,
                _ => None,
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

            Ok(Ok(deleted))
        })
        .await?;

    Ok(outcome.unwrap_or(Err(DeleteRefusal::Busy)))
}

/// The warning shown after a forced delete left a host uncleared.
pub(crate) fn skipped_warning(server: &str) -> String {
    format!(
        "Host cleanup was skipped because server {server} is unreachable. Containers, volumes and routes \
         on it may still exist and are no longer managed here; remove them when it is back online."
    )
}

/// [`delete`], recorded against who asked for it.
pub async fn destroy(
    user: &User,
    service: Service,
    remove_volumes: bool,
    mode: DeleteMode,
) -> laravel::Result<Result<Deleted, DeleteRefusal>> {
    let name = service.name.clone();
    let server_id = service.server_id;
    let mut outcome = delete(service, remove_volumes, mode, &mut UnreachableHosts::default()).await?;
    if let Ok(deleted) = &mut outcome {
        let mut audit = AuditRecorded::on(user, "service.deleted", (AuditResource::Service, &name));
        if let Some(server) = &deleted.skipped_host {
            audit = audit
                .detail(json!({ "forced": true, "skipped_host_cleanup": true, "server_id": server_id }).to_string());
            deleted.warnings.push(skipped_warning(server));
        }
        audit.await;
    }
    Ok(outcome)
}
