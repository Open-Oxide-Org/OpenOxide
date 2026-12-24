use app::events::AuditRecorded;
use app::models::{Project, Server, ServerStatus, ServerTransport, Service, ServiceKind, ServiceStatus, User};
use laravel::event::{self, EventFake};
use laravel::model::create;
use laravel::testing::prelude::*;

async fn offline_server(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "gone-1",
        host: "203.0.113.9",
        status: ServerStatus::Offline,
        transport: ServerTransport::Ssh,
    })
    .await
}

async fn service_on(owner: &User, server: &Server) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: owner.id,
        name: "Storefront",
        slug: "storefront",
    })
    .await?;
    create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "db",
        kind: ServiceKind::Database,
        status: ServiceStatus::Running,
    })
    .await
}

fn audited(events: &EventFake, expected: &'static str) {
    events.assert_dispatched_where(|event: &AuditRecorded| {
        event.action == "server.deleted" && event.metadata.as_deref().is_some_and(|meta| meta.contains(expected))
    });
}

#[laravel::test]
async fn another_user_cannot_force_remove_a_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = offline_server(&owner).await?;

    app.delete(format!("/servers/{}?force=true", server.id))
        .acting_as(&other)
        .await
        .assert_forbidden();

    assert!(Server::find(server.id).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn an_ordinary_delete_keeps_a_server_with_services(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&owner, &server).await?;

    app.delete(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/servers")
        .assert_session_has("blocked_server", server.id);

    assert!(Server::find(server.id).await?.is_some());
    assert_eq!(Service::find_or_fail(service.id).await?.server_id, Some(server.id));
    Ok(())
}

#[laravel::test]
async fn force_removing_keeps_the_services_without_a_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&owner, &server).await?;
    let events = event::fake();

    app.delete(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .json(serde_json::json!({ "force": true }))
        .await
        .assert_redirect_to("/servers");

    assert!(Server::find(server.id).await?.is_none());
    let service = Service::find_or_fail(service.id).await?;
    assert_eq!(service.server_id, None);
    assert_eq!(service.status, ServiceStatus::Idle);
    audited(&events, r#""force":true"#);
    audited(&events, "not_member");
    audited(&events, r#""unassigned_services":1"#);
    Ok(())
}

async fn swarm_node(owner: &User, name: &str, role: &str, manager: Option<u64>) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: name,
        host: "203.0.113.10",
        status: ServerStatus::Offline,
        transport: ServerTransport::Ssh,
        swarm_role: Some(role),
        swarm_node_id: Some(name),
        swarm_cluster_id: Some("cluster-a"),
        swarm_manager_server_id: manager,
    })
    .await
}

#[laravel::test]
async fn a_swarm_member_is_removed_even_without_an_online_manager(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = swarm_node(&owner, "node-a", "manager", None).await?;
    let worker = swarm_node(&owner, "node-b", "worker", Some(server.id)).await?;
    let events = event::fake();

    app.delete(format!("/servers/{}?force=true", server.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/servers");

    assert!(Server::find(server.id).await?.is_none());
    assert!(Server::find(worker.id).await?.is_some());
    audited(&events, r#""outcome":"failed""#);
    audited(&events, "No online manager");
    Ok(())
}

#[laravel::test]
async fn the_swarm_node_can_be_left_in_the_cluster(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = swarm_node(&owner, "node-a", "worker", None).await?;
    let events = event::fake();

    app.delete(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .json(serde_json::json!({ "force": true, "remove_node": false }))
        .await
        .assert_redirect_to("/servers");

    assert!(Server::find(server.id).await?.is_none());
    audited(&events, r#""outcome":"kept""#);
    Ok(())
}
