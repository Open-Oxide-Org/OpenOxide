use app::actions::{destinations, git_providers, registries, servers, ssh_keys};
use app::models::{
    AuditLog, Destination, GitProvider, Project, Registry, Server, Service, ServiceKind, SshKey, User, Workspace,
    WorkspaceRole,
};
use app::services::agent::AgentRegistry;
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

/// An owner and a member working in the same workspace.
async fn team() -> laravel::Result<(User, User, Workspace)> {
    let owner = User::factory().create().await?;
    let member = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Team", false).await?;
    workspace.switch_to(&owner).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;

    Ok((
        User::find_or_fail(owner.id).await?,
        User::find_or_fail(member.id).await?,
        workspace,
    ))
}

async fn server_of(user: &User, workspace: &Workspace) -> laravel::Result<Server> {
    create!(Server {
        user_id: user.id,
        workspace_id: Some(workspace.id),
        name: "edge",
        host: "203.0.113.7",
        port: 22,
        username: "root",
    })
    .await
}

async fn service_on(user: &User, server_id: Option<u64>, registry_id: Option<u64>) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: user.id,
        name: "p",
        slug: "p",
    })
    .await?;
    create!(Service {
        project_id: project.id,
        name: "web",
        kind: ServiceKind::App,
        server_id: server_id,
        registry_id: registry_id,
    })
    .await
}

async fn audited(action: &str) -> laravel::Result<u64> {
    AuditLog::query().filter(AuditLog::action.eq(action)).count().await
}

#[laravel::test]
async fn a_member_attaches_registries_to_a_teammates_server(app: Application) -> laravel::Result<()> {
    let (owner, member, workspace) = team().await?;
    let server = server_of(&owner, &workspace).await?;

    app.post("/registries")
        .acting_as(&member)
        .json(json!({
            "name": "shared",
            "registry_url": "ghcr.io",
            "username": "octocat",
            "password": "secret",
            "server_id": server.id,
        }))
        .await
        .assert_redirect_to("/registries");

    let registry = Registry::query()
        .filter(Registry::user_id.eq(member.id))
        .first_or_fail()
        .await?;
    assert_eq!(registry.server_id, Some(server.id));
    assert_eq!(audited("registry.created").await?, 1);
    servers::ensure_usable(&member, Some(workspace.id), Some(server.id)).await?;

    Ok(())
}

#[laravel::test]
async fn a_server_outside_the_workspace_is_not_usable(_app: Application) -> laravel::Result<()> {
    let (_owner, member, workspace) = team().await?;
    let other = Workspace::open(&member, "Elsewhere", false).await?;
    let elsewhere = server_of(&member, &other).await?;

    let found = servers::find_usable(&member, Some(workspace.id), elsewhere.id).await?;
    assert!(
        found.is_none(),
        "the member's own server in another workspace stays there"
    );

    Ok(())
}

#[laravel::test]
async fn a_registry_in_use_is_a_conflict_and_deletion_is_audited_once(_app: Application) -> laravel::Result<()> {
    let (owner, member, workspace) = team().await?;
    let registry = create!(Registry {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "r",
        registry_url: "ghcr.io",
        username: "u",
        password: "p",
    })
    .await?;
    let service = service_on(&owner, None, Some(registry.id)).await?;

    let conflict = registries::delete(&member, registry.clone()).await?.unwrap_err();
    assert_eq!(conflict.code, "registry_in_use");
    assert_eq!(audited("registry.deleted").await?, 0);

    service.delete().await?;
    registries::delete(&member, registry).await?.unwrap();
    assert_eq!(audited("registry.deleted").await?, 1);

    Ok(())
}

#[laravel::test]
async fn a_server_with_services_is_a_conflict(_app: Application) -> laravel::Result<()> {
    let (owner, member, workspace) = team().await?;
    let server = server_of(&owner, &workspace).await?;
    service_on(&owner, Some(server.id), None).await?;

    let conflict = servers::delete(&member, &AgentRegistry::default(), server.clone(), false, true)
        .await?
        .err()
        .expect("the server still has a service");
    assert_eq!(conflict.code, "server_has_services");
    assert!(Server::find(server.id).await?.is_some());
    assert_eq!(audited("server.deleted").await?, 0);

    Ok(())
}

#[laravel::test]
async fn keys_and_providers_in_use_are_conflicts(_app: Application) -> laravel::Result<()> {
    let (owner, member, workspace) = team().await?;
    let key = create!(SshKey {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "k",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "private",
    })
    .await?;
    let provider = create!(GitProvider {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "git",
        provider_type: "github",
        config_json: std::collections::BTreeMap::<String, String>::new(),
        configured: false,
        ssh_key_id: Some(key.id),
    })
    .await?;
    let mut service = service_on(&owner, None, None).await?;
    laravel::model::update!(service {
        git_provider_id: Some(provider.id),
    })
    .await?;

    let conflict = ssh_keys::delete(&member, key).await?.unwrap_err();
    assert_eq!(conflict.code, "ssh_key_used_by_git_providers");
    let conflict = git_providers::delete(&member, provider).await?.unwrap_err();
    assert_eq!(conflict.code, "git_provider_in_use");

    Ok(())
}

#[laravel::test]
async fn an_unused_destination_is_deleted_and_audited_once(_app: Application) -> laravel::Result<()> {
    let (owner, member, workspace) = team().await?;
    let destination = create!(Destination {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "d",
        bucket: "b",
        access_key: "a",
        secret_access_key: "s",
    })
    .await?;

    destinations::delete(&member, destination).await?.unwrap();
    assert_eq!(audited("destination.deleted").await?, 1);

    Ok(())
}
