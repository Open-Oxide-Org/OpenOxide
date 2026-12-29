//! Deleting a server that is down never waits on it: nothing is sent to the host.

#[path = "support/mesh_host.rs"]
mod mesh_host;

use std::time::{Duration, Instant};

use app::events::AuditRecorded;
use app::models::{
    Project, Server, ServerStatus, Service, ServiceKind, ServiceStatus, SshKey, User, WireguardNetwork, WireguardPeer,
    WireguardPeerStatus, Workspace,
};
use laravel::event::{self, EventFake};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use mesh_host::{Host, live_server};
use serde_json::json;

async fn owner() -> laravel::Result<User> {
    let mut owner = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    update!(owner {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    Ok(owner)
}

async fn go_offline(server: &mut Server) -> laravel::Result<()> {
    update!(server {
        status: ServerStatus::Offline,
        last_heartbeat_at: None::<laravel::time::Timestamp>,
    })
    .await?;
    Ok(())
}

fn audited(events: &EventFake, expected: &'static str) {
    events.assert_dispatched_where(|event: &AuditRecorded| {
        event.action == "server.deleted" && event.metadata.as_deref().is_some_and(|meta| meta.contains(expected))
    });
}

#[laravel::test]
async fn an_offline_server_is_removed_without_contacting_it(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let key = create!(SshKey {
        user_id: owner.id,
        name: "key",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "not-a-key",
        fingerprint: "SHA256:x",
    })
    .await?;
    // TEST-NET: a connection attempt would hang until the SSH timeout.
    let mut server = create!(Server {
        user_id: owner.id,
        name: "gone",
        host: "203.0.113.9",
        ssh_key_id: Some(key.id),
        agent_token: Some("secret"),
        host_fingerprint: Some("SHA256:pinned"),
    })
    .await?;
    go_offline(&mut server).await?;
    let events = event::fake();

    let started = Instant::now();
    app.delete(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/servers");

    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(Server::find(server.id).await?.is_none());
    audited(&events, r#""agent_cleanup":"skipped_offline""#);
    Ok(())
}

#[laravel::test]
async fn an_offline_mesh_member_with_services_is_force_removed_at_once(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let owner = owner().await?;
    let mut server = live_server(&owner, "edge", "93.184.216.34").await?;
    app.post("/networks")
        .acting_as(&owner)
        .json(json!({ "name": "private" }))
        .await
        .assert_redirect();
    let network = WireguardNetwork::query()
        .first()
        .await?
        .expect("the network was created");
    let host = Host::default();
    let add = app
        .post(format!("/networks/{}/peers", network.id))
        .acting_as(&owner)
        .json(json!({ "kind": "server", "server_id": server.id }));
    host.serve(async { add.await }).await.assert_status(201);
    // Applied once, so only the server being down keeps the teardown away from it.
    update!(WireguardPeer::query().filter(WireguardPeer::server_id.eq(Some(server.id))) {
        status: WireguardPeerStatus::Active,
        applied_revision: 1,
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "Storefront",
        slug: "storefront",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "db",
        kind: ServiceKind::Database,
        status: ServiceStatus::Running,
    })
    .await?;
    go_offline(&mut server).await?;
    host.clear();

    let delete = app
        .delete(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .json(json!({ "force": true }));
    host.serve(async { delete.await }).await.assert_redirect_to("/servers");

    assert!(host.scripts(server.id).is_empty());
    assert!(Server::find(server.id).await?.is_none());
    assert!(WireguardPeer::query().get().await?.is_empty());
    assert_eq!(Service::find_or_fail(service.id).await?.server_id, None);
    Ok(())
}

#[laravel::test]
async fn the_server_list_counts_assigned_services(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let mut server = live_server(&owner, "edge", "93.184.216.34").await?;
    go_offline(&mut server).await?;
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
    })
    .await?;

    // Listing also provisions the panel's own server, which is newer and so comes first.
    app.get("/servers")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("servers.1.name", "edge")
        .equals("servers.1.service_count", 1);
    Ok(())
}
