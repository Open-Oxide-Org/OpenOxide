//! Changing a Swarm service's replica count in place with `docker service scale`, without redeploying.

use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::cache;
use laravel::http::{Json, StatusCode};
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde_json::{Value, json};

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::swarm_settings::ScaleService;
use crate::http::handlers::projects::services::load_authorized_service;
use crate::models::{AuditChange, Deployment, DeploymentStatus, Service, ServiceKind, ServicePolicy, User};
use crate::services::deploy::swarm::rollout::wait_replicas;
use crate::services::deploy::swarm::settings::{DATABASE_REPLICAS, MAX_DATABASE_REPLICAS, MAX_REPLICAS, ModeKind};
use crate::services::deploy::swarm::stack_name;

/// How long the request waits for the new tasks before answering that they are still converging.
const WAIT: Duration = Duration::from_secs(20);

pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<ScaleService>,
) -> laravel::Result<Json<Value>> {
    let converged = scale(&user, service.id, form.replicas).await?;

    Ok(Json(json!({ "replicas": form.replicas, "converged": converged })))
}

/// Scales a Swarm service in place and reports whether the new tasks were up before the wait ended.
pub(crate) async fn scale(user: &User, service_id: u64, replicas: u64) -> laravel::Result<bool> {
    let mut service = Service::query().with(Service::project).find_or_fail(service_id).await?;
    user.authorize(ServicePolicy::update, &service).await?;
    if !service.on_swarm() {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "not_swarm",
            "Only Swarm services are scaled this way.",
        ));
    }
    if replicas > MAX_REPLICAS {
        invalid!(replicas => format!("Use at most {MAX_REPLICAS} replicas."));
    }
    if service.kind == ServiceKind::Database && replicas > MAX_DATABASE_REPLICAS {
        invalid!(replicas => DATABASE_REPLICAS);
    }
    let settings = service
        .swarm()
        .map_err(|error| ApiError::response(StatusCode::CONFLICT, "invalid_swarm_settings", error))?;
    if settings.mode_kind() != ModeKind::Replicated {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "not_replicated",
            "Global and job services are not scaled; they run one task per node or per completion.",
        ));
    }

    // Everything the request can be refused for is checked before the host is reached.
    let (_, executor) = load_authorized_service(user, service.id, ServicePolicy::update).await?;
    let busy = || {
        ApiError::response(
            StatusCode::CONFLICT,
            "deployment_in_progress",
            "Another operation on this service is in progress.",
        )
    };
    let name = format!("{}_app", stack_name(service.id as i64));
    let converged = cache::lock(&actions::deployments::operation_lock(service.id), 2.minutes())?
        .get(async || {
            let deploying = Deployment::query()
                .filter(Deployment::service_id.eq(service.id) & Deployment::status.is_in(DeploymentStatus::ACTIVE))
                .exists()
                .await?;
            if deploying {
                return Err(busy());
            }
            let docker = executor.docker(Duration::from_secs(60));
            docker
                .services()
                .scale()
                .service(&name, replicas as u32)
                .detach()
                .run()
                .await
                .map_err(|error| {
                    ApiError::response(
                        StatusCode::BAD_GATEWAY,
                        "remote_failed",
                        format!("docker service scale failed: {error}"),
                    )
                })?;
            Ok(wait_replicas(&docker, &name, replicas, WAIT).await.unwrap_or(false))
        })
        .await?
        .ok_or_else(busy)?;

    let before = service.clone();
    update!(service {
        replicas: replicas as i32,
    })
    .await?;
    AuditRecorded::emit_changed(
        user,
        "service.scaled",
        "deployments",
        "service",
        Some(&service.name),
        None,
        AuditChange::between(&before, &service).await,
    )
    .await;

    Ok(converged)
}
