//! Service updates. Callers authorize the service first.

use laravel::cache;
use laravel::http::StatusCode;
use laravel::model::update;
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};

use super::definition::*;
use super::variables;
use crate::actions;
use crate::actions::deployments::operation_lock;
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::services::UpdateService;
use crate::models::{
    AuditChange, DeployMode, Deployment, DeploymentStatus, Server, Service, ServiceKind, ServiceStatus, User,
};
use crate::services::deploy::swarm::settings::{DATABASE_REPLICAS, MAX_DATABASE_REPLICAS};
use crate::services::deploy::{
    LOG_DRIVERS, RESTART_POLICIES, compose_error, memory_limit, parse_labels, parse_networks, retire_from_host,
};
use crate::services::vault;

pub struct UpdatedService {
    pub service: Service,
    /// What became of the workload a change of server or deploy mode left behind.
    pub note: Option<String>,
}

/// The most replicas the service may have once `form` is saved.
pub fn replica_ceiling(service: &Service, form: &UpdateService) -> i32 {
    if service.on_swarm() || form.deploy_mode.present() == Some(&DeployMode::Swarm) {
        1000
    } else {
        10
    }
}

/// Refuses numbers out of range instead of adjusting them, so a caller reads back what it sent.
pub(super) fn validate_scale(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    if let Some(&replicas) = form.replicas.present() {
        if service.kind == ServiceKind::Database && u64::try_from(replicas).is_ok_and(|n| n > MAX_DATABASE_REPLICAS) {
            invalid!(replicas => DATABASE_REPLICAS);
        }
        let ceiling = replica_ceiling(service, form);
        if !(1..=ceiling).contains(&replicas) {
            invalid!(replicas => format!("Replicas must be between 1 and {ceiling}."));
        }
    }
    if form.healthcheck_interval.present().is_some_and(|value| *value < 1) {
        invalid!(healthcheck_interval => "The healthcheck interval must be at least 1.");
    }
    if form.healthcheck_timeout.present().is_some_and(|value| *value < 1) {
        invalid!(healthcheck_timeout => "The healthcheck timeout must be at least 1.");
    }
    if form.healthcheck_retries.present().is_some_and(|value| *value < 1) {
        invalid!(healthcheck_retries => "The healthcheck retries must be at least 1.");
    }
    Ok(())
}

/// `service` must have its project loaded.
pub async fn update(user: &User, mut service: Service, mut form: UpdateService) -> laravel::Result<UpdatedService> {
    authorized_server(user, form.server_id.present().copied().flatten()).await?;
    ensure_references_owned(
        user,
        service.project_id,
        form.environment_id.present().copied().flatten(),
        form.git_provider_id.present().copied().flatten(),
        form.ssh_key_id.present().copied().flatten(),
        form.registry_id.present().copied().flatten(),
    )
    .await?;
    ensure_source_enabled(
        form.git_provider_id
            .present()
            .copied()
            .flatten()
            .filter(|id| Some(*id) != service.git_provider_id),
        form.source_type
            .present()
            .and_then(Option::as_deref)
            .filter(|source| Some(*source) != service.source_type.as_deref()),
    )
    .await?;

    validate_scale(&service, &form)?;
    validate_runtime(&form)?;
    validate_placement(&service, &form).await?;
    if let Some(env_vars) = form.env_vars.present().and_then(|value| value.as_deref())
        && let Err(error) = vault::check_references(user.id, env_vars).await
    {
        invalid!(env_vars => error);
    }
    validate_definition(&service, &form)?;
    validate_sqld(&service, &form)?;
    if form.clear_external_port == Some(true) {
        form.external_port = Sometimes::Present(None);
    }

    let branch = match form.branch.present() {
        Some(branch) => branch.clone().unwrap_or_else(|| "main".to_string()),
        None => service.branch.clone(),
    };

    let swarm_settings = match form.server_id.present() {
        Some(server_id) => settings_on(&service, *server_id).await?,
        None => service.swarm_settings.clone(),
    };

    let before = service.clone();
    let leaving = old_host(&before, &form).await?;
    if leaving.is_some() {
        ensure_idle(before.id).await?;
    }
    let write = async || {
        update!(service {
            branch: branch,
            swarm_settings: swarm_settings,
            ..&form
        })
        .await?;
        Ok(())
    };
    // A concurrent variable patch must not be lost under a whole-text save.
    match form.env_vars {
        Sometimes::Present(_) => variables::locked(before.id, write).await?,
        Sometimes::Missing => write().await?,
    }
    let cleanup = match &leaving {
        Some(server) => Some(retire(&before, &mut service, server).await?),
        None => None,
    };
    if let Some(previous) = before.server_id.filter(|id| Some(*id) != service.server_id) {
        actions::services::forget_routes(service.id, previous).await?;
    }

    if let Some(password) = form.db_password.as_deref() {
        update!(service {
            db_password_encrypted: Some(password),
        })
        .await?;
    }

    AuditRecorded::emit_changed(
        user,
        "service.updated",
        "deployments",
        "service",
        Some(&service.name),
        None,
        AuditChange::between(&before, &service).await,
    )
    .await;

    Ok(UpdatedService { service, note: cleanup })
}

/// The server whose container or stack would be orphaned by this change of mode or server. A stack
/// moving within one cluster keeps its name, so the next deploy updates it in place.
async fn old_host(before: &Service, form: &UpdateService) -> laravel::Result<Option<Server>> {
    let mode = form.deploy_mode.present().copied().unwrap_or(before.deploy_mode);
    let server_id = form.server_id.present().copied().unwrap_or(before.server_id);
    let mode_changed = mode != before.deploy_mode && before.kind != ServiceKind::Compose;
    let moved = server_id != before.server_id;
    let Some(previous) = before.server_id.filter(|_| mode_changed || moved) else {
        return Ok(None);
    };
    let deployed = before.status != ServiceStatus::Idle
        || before.last_deployed_at.is_some()
        || Deployment::query()
            .filter(Deployment::service_id.eq(before.id))
            .exists()
            .await?;
    if !deployed {
        return Ok(None);
    }
    let Some(server) = Server::find(previous).await? else {
        return Ok(None);
    };
    if !mode_changed && before.runs_on_cluster() {
        let next = match server_id {
            Some(id) => Server::find(id).await?,
            None => None,
        };
        let same_cluster = server.swarm_cluster_id.is_some()
            && next.is_some_and(|next| next.swarm_cluster_id == server.swarm_cluster_id);
        if same_cluster {
            return Ok(None);
        }
    }
    Ok(Some(server))
}

async fn ensure_idle(service_id: u64) -> laravel::Result<()> {
    let active = Deployment::query()
        .filter(Deployment::service_id.eq(service_id))
        .filter(Deployment::status.is_in(DeploymentStatus::ACTIVE))
        .exists()
        .await?;
    if active {
        return Err(ApiError::response(
            StatusCode::CONFLICT,
            "deployment_active",
            "A deployment is in progress. Cancel it or wait before changing the server or deploy mode.",
        ));
    }
    Ok(())
}

/// Takes the workload off the old host and reports what happened. The change is saved either way,
/// so a lost server does not trap its services.
async fn retire(before: &Service, service: &mut Service, server: &Server) -> laravel::Result<String> {
    let name = &server.name;
    let removed = cache::lock(&operation_lock(before.id), 10.minutes())?
        .get(async || Ok(retire_from_host(before, server).await))
        .await?
        .unwrap_or_else(|| Err("another operation is in progress".to_string()));
    match removed {
        Ok(()) => {
            update!(service {
                status: ServiceStatus::Idle,
            })
            .await?;
            Ok(format!(
                "The old deployment on {name} was removed and its data kept there. Deploy to start it again."
            ))
        }
        Err(error) => Ok(format!(
            "Warning: the old deployment on {name} could not be removed and may still be running: {error}"
        )),
    }
}

/// The Swarm settings for a service moving to `server_id`: a pin names a node of one cluster, so it
/// would leave the service unschedulable in another.
async fn settings_on(service: &Service, server_id: Option<u64>) -> laravel::Result<Option<String>> {
    let unchanged = service.swarm_settings.clone();
    let (Some(from), Some(to)) = (service.server_id, server_id) else {
        return Ok(unchanged);
    };
    let Ok(mut settings) = service.swarm() else {
        return Ok(unchanged);
    };
    if from == to || settings.pinned_node.is_none() {
        return Ok(unchanged);
    }
    let from = Server::find(from).await?.and_then(|server| server.swarm_cluster_id);
    let to = Server::find(to).await?.and_then(|server| server.swarm_cluster_id);
    if from.is_some() && from == to {
        return Ok(unchanged);
    }
    settings.pinned_node = None;
    Ok(Some(settings.to_json()))
}

/// Judges only a changed mode, target or server, so an older combination does not block other
/// saves. Refused here rather than at the first deploy.
async fn validate_placement(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    let mode = form.deploy_mode.present().copied().unwrap_or(service.deploy_mode);
    let target = form.swarm_target.present().copied().unwrap_or(service.swarm_target);
    let server_id = form.server_id.present().copied().unwrap_or(service.server_id);
    let kind = form.kind.present().copied().unwrap_or(service.kind);
    let libsql = |kind: &Option<String>, image: &Option<String>| is_libsql(kind.as_deref(), image.as_deref());
    let now_libsql = libsql(
        form.db_kind.present().unwrap_or(&service.db_kind),
        form.image.present().unwrap_or(&service.image),
    );

    let to_swarm = mode == DeployMode::Swarm && !service.on_swarm();
    let new_target = target.filter(|_| target != service.swarm_target);
    let became_libsql = now_libsql && !libsql(&service.db_kind, &service.image);
    let moved = server_id != service.server_id;
    check_swarm_choice(
        kind,
        now_libsql,
        (to_swarm || (became_libsql && mode == DeployMode::Swarm)).then_some(DeployMode::Swarm),
        new_target,
    )?;
    if new_target.is_some() && mode != DeployMode::Swarm {
        invalid!(swarm_target => "A target only applies to Swarm services.");
    }
    if !(to_swarm || moved || mode != service.deploy_mode || target != service.swarm_target) {
        return Ok(());
    }

    let Some(server_id) = server_id else {
        if to_swarm || new_target.is_some() {
            invalid!(deploy_mode => "Pick a server before choosing Swarm.");
        }
        return Ok(());
    };
    let server = Server::find_or_fail(server_id).await?;
    if to_swarm || new_target.is_some() {
        ensure_swarm(&server).await?;
    }
    if let Some(target) = new_target {
        check_target(target, &server)?;
    }
    if let Some(message) = service.stranded_data(mode, target, &server).await? {
        return Err(ApiError::response(StatusCode::CONFLICT, "data_elsewhere", message));
    }
    Ok(())
}

/// Only what the request changes, so an old bad value does not block unrelated saves.
pub(super) fn validate_definition(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    let changed = |sent: &Sometimes<Option<String>>, stored: &Option<String>| {
        sent.present()
            .cloned()
            .flatten()
            .filter(|value| Some(value) != stored.as_ref())
    };
    if let Err(error) = memory_limit(changed(&form.memory_limit, &service.memory_limit).as_deref()) {
        invalid!(memory_limit => error);
    }
    if let Err(error) = memory_limit(changed(&form.memory_reservation, &service.memory_reservation).as_deref()) {
        invalid!(memory_reservation => error);
    }
    if let Some(error) = changed(&form.compose_yaml, &service.compose_yaml)
        .as_deref()
        .and_then(compose_error)
    {
        invalid!(compose_yaml => error);
    }
    Ok(())
}

/// A replica needs its primary and nothing else follows one, judged on the values after the save.
pub(super) fn validate_sqld(service: &Service, form: &UpdateService) -> laravel::Result<()> {
    let kind = match form.db_kind.present() {
        Some(kind) => kind.as_deref(),
        None => service.db_kind.as_deref(),
    };
    let image = match form.image.present() {
        Some(image) => image.as_deref(),
        None => service.image.as_deref(),
    };
    if service.kind != ServiceKind::Database || !is_libsql(kind, image) {
        return Ok(());
    }
    let node = form.sqld_node.present().unwrap_or(&service.sqld_node);
    let primary_url = match form.sqld_primary_url.present() {
        Some(url) => url.as_deref(),
        None => service.sqld_primary_url.as_deref(),
    };
    check_sqld(node, primary_url)
}

/// Refused here rather than at the next deploy.
pub(super) fn validate_runtime(form: &UpdateService) -> laravel::Result<()> {
    let text = |value: &Sometimes<Option<String>>| value.present().cloned().flatten().unwrap_or_default();
    let policy = text(&form.restart_policy);
    if !policy.is_empty() && !RESTART_POLICIES.contains(&policy.as_str()) {
        invalid!(restart_policy => "Unknown restart policy.");
    }
    let driver = text(&form.log_driver);
    if !driver.is_empty() && !LOG_DRIVERS.contains(&driver.as_str()) {
        invalid!(log_driver => "Unknown log driver.");
    }
    if let Some(Some(seconds)) = form.stop_grace_period.present()
        && !(0..=3600).contains(seconds)
    {
        invalid!(stop_grace_period => "Stop grace period must be between 0 and 3600 seconds.");
    }
    if let Err(error) = parse_labels(&text(&form.container_labels)) {
        invalid!(container_labels => error);
    }
    if let Err(error) = parse_networks(&text(&form.custom_networks)) {
        invalid!(custom_networks => error);
    }
    Ok(())
}
