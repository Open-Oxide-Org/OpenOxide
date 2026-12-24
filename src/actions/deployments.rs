use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::{cache, db};

use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::jobs::DeployService;
use crate::jobs::deploy_service::NO_SERVER;
use crate::models::{Deployment, DeploymentStatus, Project, Service, ServiceKind, ServiceStatus, User};

/// Held while something changes a service's container: queueing a deploy, stop, restart.
pub fn operation_lock(service_id: u64) -> String {
    format!("service-operation:{service_id}")
}

/// What asked for a deployment, which decides what happens while another one is active.
enum Trigger<'a> {
    Request {
        request_id: Option<&'a str>,
        rollback_of: Option<u64>,
    },
    Push {
        request_id: Option<&'a str>,
        commit: Option<&'a str>,
    },
    /// The push that waited for the previous deployment.
    Pending,
}

/// Queues a deployment. A repeated `request_id` returns the deployment it already created;
/// otherwise a service without a server, or with a queued or running deployment, answers 409.
pub async fn start(user: &User, service: &Service, request_id: Option<&str>) -> laravel::Result<Deployment> {
    let trigger = Trigger::Request {
        request_id,
        rollback_of: None,
    };
    required(queue(user, service, trigger).await?)
}

/// Like [`start`] for a Git push, except that a push during an active deployment is held instead of
/// refused: only the latest one is kept, and it is queued once that deployment ends. `None` when held.
pub async fn push(
    user: &User,
    service: &Service,
    request_id: Option<&str>,
    commit: Option<&str>,
) -> laravel::Result<Option<Deployment>> {
    queue(user, service, Trigger::Push { request_id, commit }).await
}

/// Queues the held push, if there is one and nothing else is active.
pub async fn start_pending(service_id: u64) -> laravel::Result<Option<Deployment>> {
    let Some(service) = Service::find(service_id).await? else {
        return Ok(None);
    };
    if service.pending_deploy_at.is_none() {
        return Ok(None);
    }
    let owner = Project::query().find_or_fail(service.project_id).await?.user_id;
    let owner = User::query().find_or_fail(owner).await?;

    queue(&owner, &service, Trigger::Pending).await
}

/// Queues a deployment of what an earlier successful one ran, with the service's current settings.
pub async fn rollback(user: &User, service: &Service, source: &Deployment) -> laravel::Result<Deployment> {
    let refused = |message: &str| ApiError::response(StatusCode::CONFLICT, "rollback_unavailable", message);
    if service.kind == ServiceKind::Database {
        return Err(refused("Databases cannot be rolled back."));
    }
    if source.status != DeploymentStatus::Succeeded || !source.rollbackable {
        return Err(refused("That deployment kept nothing to roll back to."));
    }
    let current = Deployment::query()
        .filter(Deployment::service_id.eq(service.id) & Deployment::status.eq(DeploymentStatus::Succeeded))
        .order_by(Deployment::id.desc())
        .first()
        .await?;
    if current.is_some_and(|current| current.id == source.id) {
        return Err(refused("That deployment is the one currently running."));
    }

    let trigger = Trigger::Request {
        request_id: None,
        rollback_of: Some(source.id),
    };
    required(queue(user, service, trigger).await?)
}

/// Only pushes are ever held, so a request always has its deployment.
fn required(deployment: Option<Deployment>) -> laravel::Result<Deployment> {
    deployment.ok_or_else(|| laravel::Error::msg("The deployment was not queued."))
}

async fn hold(service_id: u64, held: bool, commit: Option<&str>, request_id: Option<&str>) -> laravel::Result<()> {
    update!(Service::query().filter(Service::id.eq(service_id)) {
        pending_deploy_at: held.then(laravel::now),
        pending_deploy_commit: commit,
        pending_deploy_request_id: request_id,
    })
    .await?;
    Ok(())
}

async fn queue(user: &User, service: &Service, trigger: Trigger<'_>) -> laravel::Result<Option<Deployment>> {
    let service_id = service.id;

    // Acquired outside the transaction so it is released only after the commit.
    let (deployment, created, rollback_of) = cache::lock(&operation_lock(service_id), 30.seconds())?
        .block(5.seconds())
        .get(async || {
            db::transaction_with_attempts(3, async |_| {
                // Boxed: a debug build copies this future into each wrapper's poll frame, which
                // overflows a worker's default stack.
                Box::pin(async {
                    // Writing first serializes concurrent requests on both SQLite and Postgres...
                    update!(Service::query().filter(Service::id.eq(service_id)) {
                        updated_at: laravel::now(),
                    })
                    .await?;

                    let fresh = Service::query().find_or_fail(service_id).await?;
                    let (request_id, commit, rollback_of) = match trigger {
                        Trigger::Request {
                            request_id,
                            rollback_of,
                        } => (request_id.map(str::to_string), None, rollback_of),
                        Trigger::Push { request_id, commit } => {
                            (request_id.map(str::to_string), commit.map(str::to_string), None)
                        }
                        Trigger::Pending => {
                            if fresh.pending_deploy_at.is_none() {
                                return Ok((None, false, None));
                            }
                            if !fresh.auto_deploy || fresh.server_id.is_none() {
                                hold(service_id, false, None, None).await?;
                                return Ok((None, false, None));
                            }
                            (fresh.pending_deploy_request_id, fresh.pending_deploy_commit, None)
                        }
                    };

                    if let Some(request_id) = request_id.as_deref() {
                        let replayed = Deployment::query()
                            .filter(Deployment::service_id.eq(service_id) & Deployment::request_id.eq(request_id))
                            .first()
                            .await?;
                        if let Some(deployment) = replayed {
                            if matches!(trigger, Trigger::Pending) {
                                hold(service_id, false, None, None).await?;
                            }
                            return Ok((Some(deployment), false, rollback_of));
                        }
                    }

                    if fresh.server_id.is_none() {
                        return Err(ApiError::response(StatusCode::CONFLICT, "no_server", NO_SERVER));
                    }

                    let busy = Deployment::query()
                        .filter(
                            Deployment::service_id.eq(service_id) & Deployment::status.is_in(DeploymentStatus::ACTIVE),
                        )
                        .exists()
                        .await?;
                    if busy {
                        return match trigger {
                            Trigger::Request { .. } => Err(ApiError::response(
                                StatusCode::CONFLICT,
                                "deployment_in_progress",
                                "Deployment already in progress.",
                            )),
                            Trigger::Push { .. } => {
                                hold(service_id, true, commit.as_deref(), request_id.as_deref()).await?;
                                Ok((None, false, None))
                            }
                            Trigger::Pending => Ok((None, false, None)),
                        };
                    }

                    let deployment = create!(Deployment {
                        service_id: service_id,
                        status: DeploymentStatus::Queued,
                        request_id: request_id,
                        commit_sha: commit,
                        rollback_of_id: rollback_of,
                    })
                    .await?;
                    // Whatever was held is older than this deployment, which fetches the branch afresh.
                    if fresh.pending_deploy_at.is_some() {
                        hold(service_id, false, None, None).await?;
                    }
                    DeployService {
                        deployment_id: deployment.id,
                    }
                    .dispatch()
                    .await?;

                    Ok((Some(deployment), true, rollback_of))
                })
                .await
            })
            .await
        })
        .await?;

    if created && let Some(deployment) = &deployment {
        let (action, detail) = match rollback_of {
            Some(source) => (
                "deployment.rolled_back",
                format!("Deployment #{} rolls back to #{source}", deployment.id),
            ),
            None => ("deployment.triggered", format!("Deployment #{}", deployment.id)),
        };
        AuditRecorded::emit(
            user,
            action,
            "deployments",
            "service",
            Some(&service.name),
            Some(&detail),
        )
        .await;
    }

    Ok(deployment)
}

/// Locks a deployment for the current transaction if it is still in one of `from`, so a
/// cancellation and the worker cannot overwrite each other.
pub async fn lock_in(id: u64, from: &[DeploymentStatus]) -> laravel::Result<Option<Deployment>> {
    let locked = update!(Deployment::query().filter(Deployment::id.eq(id) & Deployment::status.is_in(from.to_vec())) {
        updated_at: laravel::now(),
    })
    .await?;
    if locked == 0 {
        return Ok(None);
    }

    Deployment::find(id).await
}

/// Cancels a queued or running deployment; the worker notices and stops. Answers 409 once finished.
pub async fn cancel(user: &User, service: &Service, deployment_id: u64) -> laravel::Result<Deployment> {
    let service_id = service.id;

    let deployment = db::transaction_with_attempts(3, async |_| {
        let Some(mut deployment) = lock_in(deployment_id, &DeploymentStatus::ACTIVE).await? else {
            return Err(ApiError::response(
                StatusCode::CONFLICT,
                "deployment_finished",
                "Deployment has already finished.",
            ));
        };
        update!(deployment {
            status: DeploymentStatus::Cancelled,
            finished_at: Some(laravel::now()),
        })
        .await?;

        let mut service = Service::query().find_or_fail(service_id).await?;
        if service.status == ServiceStatus::Building {
            let status = match service.last_deployed_at {
                Some(_) => ServiceStatus::Running,
                None => ServiceStatus::Idle,
            };
            update!(service { status: status }).await?;
        }

        Ok(deployment)
    })
    .await?;

    AuditRecorded::emit(
        user,
        "deployment.cancelled",
        "deployments",
        "service",
        Some(&service.name),
        Some(&format!("Deployment #{}", deployment.id)),
    )
    .await;

    Ok(deployment)
}
