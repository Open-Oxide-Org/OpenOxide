//! What a service's definition may say, shared by create and update.

use laravel::http::StatusCode;
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::http::dto::errors::ApiError;
use crate::http::dto::services::StoreService;
use crate::models::{
    DeployMode, Environment, GitProvider, Registry, Server, ServerPolicy, ServiceKind, SshKey, SwarmTarget, User,
    Workspace,
};
use crate::services::deploy::sqld_error;
use crate::services::git;
use crate::services::swarm;

pub(crate) async fn authorized_server(user: &User, server_id: Option<u64>) -> laravel::Result<Option<Server>> {
    let Some(id) = server_id else {
        return Ok(None);
    };
    let server = Server::query().find_or_fail(id).await?;
    user.authorize(ServerPolicy::view, &server).await?;

    Ok(Some(server))
}

/// New services land on Swarm when their server is in one: managers, and workers with a manager the
/// panel knows. The cached state is refreshed first because the periodic sync skips servers that
/// never opted in. Compose keeps its own stack flow, and libSQL stays standalone as in Dokploy.
pub(crate) async fn default_deploy_mode(server: Option<&mut Server>, kind: ServiceKind, libsql: bool) -> DeployMode {
    let Some(server) = server.filter(|_| kind != ServiceKind::Compose && !libsql) else {
        return DeployMode::Standalone;
    };
    let fresh = server
        .swarm_checked_at
        .is_some_and(|at| laravel::now().timestamp().as_second() - at.as_second() < 60);
    if !server.swarm_manager() && !fresh {
        let refresh = swarm::sync(server);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), refresh).await;
    }

    if server.swarm_manager() || (server.swarm_worker() && server.control_server().await.is_ok()) {
        DeployMode::Swarm
    } else {
        DeployMode::Standalone
    }
}

/// The mode a new service gets, refusing a requested mode or target that could never deploy.
pub(crate) async fn new_deploy_mode(form: &StoreService, mut server: Option<Server>) -> laravel::Result<DeployMode> {
    let libsql = is_libsql(form.db_kind.as_deref(), form.image.as_deref());
    check_swarm_choice(form.kind, libsql, form.deploy_mode, form.swarm_target)?;
    let mode = match form.deploy_mode {
        Some(mode) => mode,
        None => default_deploy_mode(server.as_mut(), form.kind, libsql).await,
    };
    if form.deploy_mode == Some(DeployMode::Swarm) || form.swarm_target.is_some() {
        let Some(server) = &server else {
            invalid!(deploy_mode => "Pick a server before choosing Swarm.");
        };
        if mode != DeployMode::Swarm && form.deploy_mode.is_some() {
            invalid!(swarm_target => "A target only applies to Swarm services.");
        }
        ensure_swarm(server).await?;
        if let Some(target) = form.swarm_target {
            check_target(target, server)?;
        }
        return Ok(DeployMode::Swarm);
    }
    Ok(mode)
}

/// Compose and libSQL have no Swarm mode of their own. A libSQL replica follows its primary's
/// address, which only holds while both stay standalone.
pub(crate) fn check_swarm_choice(
    kind: ServiceKind,
    libsql: bool,
    mode: Option<DeployMode>,
    target: Option<SwarmTarget>,
) -> laravel::Result<()> {
    let wanted = mode == Some(DeployMode::Swarm);
    if kind == ServiceKind::Compose {
        if wanted {
            invalid!(deploy_mode => "Compose services reach Swarm through the STACK type.");
        }
        if target.is_some() {
            invalid!(swarm_target => "A compose stack is placed by its own compose file.");
        }
    }
    if kind == ServiceKind::Database && libsql {
        if wanted {
            invalid!(deploy_mode => "libSQL runs standalone only.");
        }
        if target.is_some() {
            invalid!(swarm_target => "libSQL runs standalone only, so it has no Swarm target.");
        }
    }
    Ok(())
}

pub(crate) fn swarm_unavailable(message: String) -> laravel::Error {
    ApiError::response(StatusCode::CONFLICT, "swarm_unavailable", message)
}

/// Swarm needs a server in a Swarm whose manager the panel can reach.
pub(crate) async fn ensure_swarm(server: &Server) -> laravel::Result<()> {
    if server.swarm_role.is_none() {
        return Err(swarm_unavailable(format!(
            "{} is not in a Swarm. Initialise or join one from Infrastructure first.",
            server.name
        )));
    }
    swarm::resolve(server).await.map(drop).map_err(swarm_unavailable)
}

pub(crate) fn check_target(target: SwarmTarget, server: &Server) -> laravel::Result<()> {
    target.placement(server).map(drop).map_err(swarm_unavailable)
}

/// The environment must be in the service's project; the integrations must be the user's own.
pub(crate) async fn ensure_references_owned(
    user: &User,
    project_id: u64,
    environment_id: Option<u64>,
    git_provider_id: Option<u64>,
    ssh_key_id: Option<u64>,
    registry_id: Option<u64>,
) -> laravel::Result<()> {
    let scope = Workspace::active(user).await?.scope();
    if let Some(id) = environment_id
        && !Environment::query()
            .filter(Environment::id.eq(id) & Environment::project_id.eq(project_id))
            .exists()
            .await?
    {
        invalid!(environment_id => "Selected environment was not found.");
    }
    if let Some(id) = git_provider_id
        && !GitProvider::query()
            .filter(GitProvider::id.eq(id) & crate::in_workspace!(GitProvider, scope))
            .exists()
            .await?
    {
        invalid!(git_provider_id => "Selected Git provider was not found.");
    }
    if let Some(id) = ssh_key_id
        && !SshKey::query()
            .filter(SshKey::id.eq(id) & crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
            .exists()
            .await?
    {
        invalid!(ssh_key_id => "Selected SSH key was not found.");
    }
    if let Some(id) = registry_id
        && !Registry::query()
            .filter(Registry::id.eq(id) & crate::in_workspace!(Registry, scope))
            .exists()
            .await?
    {
        invalid!(registry_id => "Selected registry was not found.");
    }

    Ok(())
}

/// Applies to a newly chosen source only, so a service saved earlier can still be edited.
pub(crate) async fn ensure_source_enabled(
    git_provider_id: Option<u64>,
    source_type: Option<&str>,
) -> laravel::Result<()> {
    if source_type.is_some_and(git::is_disabled) {
        invalid!(source_type => git::BITBUCKET_DISABLED);
    }
    if let Some(id) = git_provider_id
        && let Some(provider) = GitProvider::find(id).await?
        && git::is_disabled(&provider.provider_type)
    {
        invalid!(git_provider_id => git::BITBUCKET_DISABLED);
    }
    Ok(())
}

pub(crate) fn check_sqld(node: &str, primary_url: Option<&str>) -> laravel::Result<()> {
    match sqld_error(node, primary_url) {
        Some(("sqld_node", error)) => invalid!(sqld_node => error),
        Some((_, error)) => invalid!(sqld_primary_url => error),
        None => Ok(()),
    }
}

pub(crate) fn is_libsql(db_kind: Option<&str>, image: Option<&str>) -> bool {
    db_kind
        .filter(|kind| !kind.is_empty())
        .or(image)
        .is_some_and(|kind| kind.to_ascii_lowercase().contains("libsql"))
}
