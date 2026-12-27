//! Service creation. Callers authorize the project first.

use laravel::cache;
use laravel::db;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::{Sometimes, invalid};

use super::definition::*;
use super::update::{validate_definition, validate_runtime, validate_scale, validate_sqld};
use crate::events::AuditRecorded;
use crate::http::dto::errors::ApiError;
use crate::http::dto::services::{StoreService, UpdateService};
use crate::models::{DeployMode, Project, Service, ServiceKind, ServiceStatus, SwarmTarget, User};
use crate::services::deploy::{compose_error, memory_limit};
use crate::services::vault;

const MAX_REQUEST_ID: usize = 100;

pub struct NewService {
    pub definition: StoreService,
    /// Everything a service can only be given once it exists, such as replicas and the healthcheck.
    /// Fields that `definition` also has are ignored here.
    pub settings: Option<UpdateService>,
    /// Repeating it in the same project returns the service it first created.
    pub request_id: Option<String>,
}

pub async fn create(user: &User, project: &Project, new: NewService) -> laravel::Result<Service> {
    let Some(request_id) = new.request_id.clone() else {
        return insert(user, project, new).await;
    };
    if request_id.is_empty() || request_id.len() > MAX_REQUEST_ID {
        invalid!(request_id => format!("Use 1 to {MAX_REQUEST_ID} characters."));
    }

    cache::lock(&format!("projects.{}.services.{request_id}", project.id), 2.minutes())?
        .block(10.seconds())
        .get(async || {
            let existing = Service::query()
                .filter(Service::project_id.eq(project.id) & Service::request_id.eq(request_id.as_str()))
                .first()
                .await?;
            match existing {
                Some(service) if service.name == new.definition.name && service.kind == new.definition.kind => {
                    Ok(service)
                }
                Some(_) => Err(ApiError::response(
                    StatusCode::CONFLICT,
                    "request_id_reused",
                    "This request id already created a different service.",
                )),
                None => insert(user, project, new).await,
            }
        })
        .await
}

async fn insert(user: &User, project: &Project, new: NewService) -> laravel::Result<Service> {
    let NewService {
        definition: form,
        settings,
        request_id,
    } = new;

    let server = authorized_server(user, form.server_id).await?;
    let server_id = server.as_ref().map(|server| server.id);
    let deploy_mode = new_deploy_mode(&form, server).await?;
    ensure_references_owned(
        user,
        project.id,
        form.environment_id,
        form.git_provider_id,
        form.ssh_key_id,
        form.registry_id,
    )
    .await?;
    let source_type = settings
        .as_ref()
        .and_then(|settings| settings.source_type.present()?.as_deref());
    ensure_source_enabled(form.git_provider_id, source_type).await?;
    // New services stay on the chosen server; `Anywhere` has to be asked for.
    let swarm_target = form
        .swarm_target
        .or((deploy_mode == DeployMode::Swarm).then_some(SwarmTarget::Pinned));

    if let Err(error) = memory_limit(form.memory_limit.as_deref()) {
        invalid!(memory_limit => error);
    }
    if let Some(error) = form.compose_yaml.as_deref().and_then(compose_error) {
        invalid!(compose_yaml => error);
    }
    let sqld_node = form.sqld_node.as_deref().unwrap_or("primary");
    if form.kind == ServiceKind::Database && is_libsql(form.db_kind.as_deref(), form.image.as_deref()) {
        check_sqld(sqld_node, form.sqld_primary_url.as_deref())?;
    }
    if let Some(env_vars) = form.env_vars.as_deref()
        && let Err(error) = vault::check_references(user.id, env_vars).await
    {
        invalid!(env_vars => error);
    }

    let branch = form.branch.as_deref().unwrap_or("main");
    let build_type = form
        .build_type
        .as_deref()
        .or((form.kind == ServiceKind::App).then_some("RAILPACK"));
    let compose_type = form
        .compose_type
        .as_deref()
        .or((form.kind == ServiceKind::Compose).then_some("DOCKER-COMPOSE"));

    // A refused setting must leave no half-configured service behind.
    let service = db::transaction(async |_| {
        let mut service = create!(Service {
            project_id: project.id,
            environment_id: form.environment_id,
            server_id: server_id,
            deploy_mode: deploy_mode,
            swarm_target: swarm_target,
            name: &form.name,
            description: form.description.as_deref(),
            kind: form.kind,
            image: form.image.as_deref(),
            repo_url: form.repo_url.as_deref(),
            branch: branch,
            dockerfile_path: form.dockerfile_path.as_deref(),
            build_type: build_type,
            runtime: form.runtime.as_deref(),
            compose_yaml: form.compose_yaml.as_deref(),
            compose_type: compose_type,
            cpu_limit: form.cpu_limit.as_deref(),
            memory_limit: form.memory_limit.as_deref(),
            db_kind: form.db_kind.as_deref(),
            db_name: form.db_name.as_deref(),
            db_user: form.db_user.as_deref(),
            db_password_encrypted: form.db_password.as_deref(),
            git_provider_id: form.git_provider_id,
            ssh_key_id: form.ssh_key_id,
            registry_id: form.registry_id,
            install_command: form.install_command.as_deref(),
            build_command: form.build_command.as_deref(),
            start_command: form.start_command.as_deref(),
            auto_deploy: form.auto_deploy,
            port: form.port,
            domain: form.domain.as_deref(),
            env_vars_encrypted: form.env_vars.as_deref(),
            sqld_node: sqld_node,
            sqld_primary_url: form.sqld_primary_url.as_deref().filter(|url| !url.trim().is_empty()),
            enable_namespaces: form.enable_namespaces,
            status: ServiceStatus::Idle,
            request_id: request_id.as_deref(),
        })
        .await?;

        if let Some(settings) = settings {
            let mut settings = settings_only(settings);
            validate_scale(&service, &settings)?;
            validate_runtime(&settings)?;
            validate_definition(&service, &settings)?;
            validate_sqld(&service, &settings)?;
            if settings.clear_external_port == Some(true) {
                settings.external_port = Sometimes::Present(None);
            }
            update!(service { ..&settings }).await?;
        }

        Ok(service)
    })
    .await?;

    AuditRecorded::emit(
        user,
        "service.created",
        "deployments",
        "service",
        Some(&form.name),
        None,
    )
    .await;

    Ok(service)
}

/// Drops what the definition already decided, so an explicit `null` cannot undo a default.
fn settings_only(mut settings: UpdateService) -> UpdateService {
    macro_rules! missing {
        ($($field:ident),* $(,)?) => {
            $(settings.$field = Sometimes::Missing;)*
        };
    }
    missing!(
        environment_id,
        server_id,
        name,
        description,
        kind,
        image,
        repo_url,
        branch,
        dockerfile_path,
        build_type,
        compose_yaml,
        compose_type,
        cpu_limit,
        memory_limit,
        db_kind,
        db_name,
        db_user,
        git_provider_id,
        ssh_key_id,
        registry_id,
        install_command,
        build_command,
        start_command,
        auto_deploy,
        port,
        domain,
        env_vars,
        sqld_node,
        sqld_primary_url,
        enable_namespaces,
        deploy_mode,
        swarm_target,
    );
    settings
}
