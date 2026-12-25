//! What `/swarm` says about a cluster whose servers have gone away since it was last read.

use app::models::{Server, ServerStatus, SwarmSnapshot, User};
use app::services::agent::seconds_ago;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

fn node(id: &str, addr: &str) -> Value {
    json!({
        "id": id, "hostname": id, "role": "manager", "availability": "active", "status": "ready",
        "addr": addr, "leader": false, "reachability": "reachable", "engine_version": "29.0.0",
        "labels": {}, "current": false,
    })
}

async fn member(owner: &User, name: &str, host: &str, status: ServerStatus) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: host,
    })
    .await?;
    update!(server {
        status: status,
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some(name),
        swarm_cluster_id: Some("c1"),
    })
    .await?;

    Ok(server)
}

/// Two managers of one cluster, and a fresh snapshot of the first that still says both are ready.
async fn cluster(first: ServerStatus, second: ServerStatus, error: Option<&str>) -> laravel::Result<(User, Server)> {
    let owner = create!(User {
        name: "Owner",
        email: "swarm-status@example.com",
        password: "password123",
    })
    .await?;
    let one = member(&owner, "one", "10.0.0.1", first).await?;
    member(&owner, "two", "10.0.0.2", second).await?;
    let state = json!({
        "status": {
            "state": "active", "active": true, "manager": true, "node_id": "one", "node_addr": null,
            "nodes": 2, "managers": 2, "cluster_id": "c1", "error": null,
        },
        "nodes": [node("one", "10.0.0.1"), node("two", "10.0.0.2")],
        "nodes_error": null,
        "control_server_id": one.id,
    })
    .to_string();
    create!(SwarmSnapshot {
        server_id: one.id,
        state: Some(state.as_str()),
        error: error,
        synced_at: Some(seconds_ago(1)),
    })
    .await?;

    Ok((owner, one))
}

async fn served(app: &Application, owner: &User, server: &Server) -> Value {
    app.get(format!("/servers/{}/swarm", server.id))
        .acting_as(owner)
        .await
        .assert_ok()
        .json()["snapshot"]
        .take()
}

#[laravel::test]
async fn a_cluster_whose_managers_are_offline_is_unreachable(app: Application) -> laravel::Result<()> {
    let (owner, server) = cluster(ServerStatus::Offline, ServerStatus::Offline, Some("timed out")).await?;

    let snapshot = served(&app, &owner, &server).await;

    assert_eq!(snapshot["manager_reachable"], false);
    assert_eq!(snapshot["overview"]["nodes"][0]["server_status"], "offline");
    assert_eq!(snapshot["overview"]["nodes"][1]["server_status"], "offline");
    // The stored read is history and stays as it was.
    assert_eq!(snapshot["overview"]["nodes"][0]["status"], "ready");

    let page = app.get("/swarm").acting_as(&owner).await;
    page.assert_inertia()
        .component("Swarm")
        .equals("initialSnapshots.0.manager_reachable", false);

    Ok(())
}

#[laravel::test]
async fn a_failed_read_is_still_reachable_through_another_online_manager(app: Application) -> laravel::Result<()> {
    let (owner, server) = cluster(ServerStatus::Offline, ServerStatus::Online, Some("timed out")).await?;

    let snapshot = served(&app, &owner, &server).await;

    assert_eq!(snapshot["manager_reachable"], true);
    assert_eq!(snapshot["error"], "timed out");
    assert_eq!(snapshot["overview"]["nodes"][0]["server_status"], "offline");
    assert_eq!(snapshot["overview"]["nodes"][1]["server_status"], "online");

    Ok(())
}

#[laravel::test]
async fn a_healthy_cluster_is_reachable(app: Application) -> laravel::Result<()> {
    let (owner, server) = cluster(ServerStatus::Online, ServerStatus::Online, None).await?;

    let snapshot = served(&app, &owner, &server).await;

    assert_eq!(snapshot["manager_reachable"], true);
    assert_eq!(snapshot["overview"]["nodes"][1]["server_status"], "online");

    Ok(())
}
