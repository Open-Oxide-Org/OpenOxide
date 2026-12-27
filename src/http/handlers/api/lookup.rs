//! Every id a token names is looked up inside its workspace before anything else happens, because
//! policies also pass an owner's rows from their other workspaces. Outside it, the answer is 404.

use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::http::handlers::deployments::owned_by;
use crate::models::{
    ActiveWorkspace, Deployment, Destination, DestinationPolicy, Environment, EnvironmentPolicy, GitProvider,
    GitProviderPolicy, Project, ProjectPolicy, Registry, RegistryPolicy, Server, ServerPolicy, Service, ServiceBackup,
    ServiceDomain, ServiceMount, ServicePolicy, SshKey, SshKeyPolicy, User, Workspace,
};

pub async fn project(user: &User, id: u64) -> laravel::Result<(ActiveWorkspace, Project)> {
    let workspace = Workspace::active(user).await?;
    let project = Project::query()
        .filter(Project::id.eq(id) & crate::in_workspace!(Project, workspace.scope()))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(ProjectPolicy::view, &project).await?;

    Ok((workspace, project))
}

pub async fn environment(user: &User, id: u64) -> laravel::Result<Environment> {
    let scope = Workspace::active(user).await?.scope();
    let environment = Environment::query()
        .filter(Environment::id.eq(id))
        .filter(Environment::project.exists_where(crate::in_workspace!(Project, scope)))
        .with(Environment::project)
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(EnvironmentPolicy::view, &environment).await?;

    Ok(environment)
}

/// The service with its project loaded.
pub async fn service(user: &User, id: u64) -> laravel::Result<Service> {
    let scope = Workspace::active(user).await?.scope();
    let service = Service::query()
        .filter(Service::id.eq(id))
        .filter(Service::project.exists_where(crate::in_workspace!(Project, scope)))
        .with(Service::project)
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(ServicePolicy::update, &service).await?;

    Ok(service)
}

/// The domain and its service.
pub async fn domain(user: &User, id: u64) -> laravel::Result<(ServiceDomain, Service)> {
    let domain = ServiceDomain::find(id).await?.ok_or_else(ApiError::not_found)?;
    let service = service(user, domain.service_id).await?;

    Ok((domain, service))
}

pub async fn deployment(user: &User, id: u64) -> laravel::Result<Deployment> {
    owned_by(user)
        .await?
        .filter(Deployment::id.eq(id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)
}

/// The workspace's servers, and the viewer's local one.
pub async fn server(user: &User, id: u64) -> laravel::Result<Server> {
    let scope = Workspace::active(user).await?.scope();
    let server = Server::query()
        .filter(Server::id.eq(id))
        .filter(crate::workspace_servers!(scope))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(ServerPolicy::view, &server).await?;

    Ok(server)
}

/// The panel's own key is not a resource.
pub async fn ssh_key(user: &User, id: u64) -> laravel::Result<SshKey> {
    let scope = Workspace::active(user).await?.scope();
    let key = SshKey::query()
        .filter(SshKey::id.eq(id) & crate::in_workspace!(SshKey, scope) & SshKey::is_local.is_null())
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(SshKeyPolicy::view, &key).await?;

    Ok(key)
}

pub async fn destination(user: &User, id: u64) -> laravel::Result<Destination> {
    let scope = Workspace::active(user).await?.scope();
    let destination = Destination::query()
        .filter(Destination::id.eq(id) & crate::in_workspace!(Destination, scope))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(DestinationPolicy::view, &destination).await?;

    Ok(destination)
}

pub async fn registry(user: &User, id: u64) -> laravel::Result<Registry> {
    let scope = Workspace::active(user).await?.scope();
    let registry = Registry::query()
        .filter(Registry::id.eq(id) & crate::in_workspace!(Registry, scope))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(RegistryPolicy::view, &registry).await?;

    Ok(registry)
}

pub async fn git_provider(user: &User, id: u64) -> laravel::Result<GitProvider> {
    let scope = Workspace::active(user).await?.scope();
    let provider = GitProvider::query()
        .filter(GitProvider::id.eq(id) & crate::in_workspace!(GitProvider, scope))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    user.authorize(GitProviderPolicy::view, &provider).await?;

    Ok(provider)
}

/// The mount and its service.
pub async fn mount(user: &User, id: u64) -> laravel::Result<(ServiceMount, Service)> {
    let mount = ServiceMount::find(id).await?.ok_or_else(ApiError::not_found)?;
    let service = service(user, mount.service_id).await?;

    Ok((mount, service))
}

/// The backup rule and its service.
pub async fn backup(user: &User, id: u64) -> laravel::Result<(ServiceBackup, Service)> {
    let backup = ServiceBackup::find(id).await?.ok_or_else(ApiError::not_found)?;
    let service = service(user, backup.service_id).await?;

    Ok((backup, service))
}

/// Refuses a server the workspace cannot see, which the server policy alone would let an owner use.
pub async fn ensure_server(user: &User, id: Option<u64>) -> laravel::Result<()> {
    if let Some(id) = id {
        server(user, id).await?;
    }

    Ok(())
}

pub async fn ensure_ssh_key(user: &User, id: Option<u64>) -> laravel::Result<()> {
    if let Some(id) = id {
        ssh_key(user, id).await?;
    }

    Ok(())
}

pub async fn ensure_destination(user: &User, id: Option<u64>) -> laravel::Result<()> {
    if let Some(id) = id {
        destination(user, id).await?;
    }

    Ok(())
}
