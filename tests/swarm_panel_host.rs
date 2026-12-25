//! The panel's own machine can never be taken out of its Swarm from the panel.

use app::events::SwarmOperationChanged;
use app::jobs::{RunSwarmOperation, SwarmOperation};
use app::models::{AgentCommand, AgentStatus, Server, ServerStatus, ServerTransport, User};
use app::services::swarm::{NodeState, PANEL_HOST_LEAVE_REFUSED, SwarmNode, is_panel_node};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use laravel::{broadcast, queue};
use serde_json::json;

async fn owner() -> laravel::Result<User> {
    create!(User {
        name: "Owner",
        email: "panel-host@example.com",
        password: "password123",
    })
    .await
}

/// A connected manager of cluster `c1`, so only the panel-host guard can refuse it.
async fn member(owner: &User, name: &str, host: &str, node_id: &str, is_local: bool) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        is_local: is_local.then_some(true),
        name: name,
        host: host,
        status: ServerStatus::Online,
        transport: ServerTransport::Agent,
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now()),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some(node_id),
        swarm_cluster_id: Some("c1"),
    })
    .await?;

    Ok(server)
}

#[laravel::test]
async fn the_panel_host_cannot_leave_its_swarm(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let local = member(&owner, "localhost", "127.0.0.1", "local1", true).await?;
    let queue = queue::fake();

    for url in [
        format!("/servers/{}/swarm", local.id),
        format!("/servers/{}/swarm?force=1", local.id),
    ] {
        app.delete(url)
            .acting_as(&owner)
            .json(json!({}))
            .await
            .assert_forbidden()
            .assert_see(PANEL_HOST_LEAVE_REFUSED);
    }

    queue.assert_pushed_times::<RunSwarmOperation>(0);
    Ok(())
}

#[laravel::test]
async fn a_remote_server_still_leaves(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let remote = member(&owner, "remote", "10.0.0.2", "remote1", false).await?;
    let queue = queue::fake();

    app.delete(format!("/servers/{}/swarm", remote.id))
        .acting_as(&owner)
        .json(json!({}))
        .await
        .assert_status(202);

    queue.assert_pushed_times::<RunSwarmOperation>(1);
    Ok(())
}

#[laravel::test]
async fn the_panel_hosts_node_cannot_be_removed_through_any_server(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let local = member(&owner, "localhost", "127.0.0.1", "local1", true).await?;
    let remote = member(&owner, "remote", "10.0.0.2", "remote1", false).await?;
    let queue = queue::fake();

    for server in [&local, &remote] {
        app.delete(format!("/servers/{}/swarm/nodes/local1", server.id))
            .acting_as(&owner)
            .json(json!({}))
            .await
            .assert_forbidden();
    }
    queue.assert_pushed_times::<RunSwarmOperation>(0);

    app.delete(format!("/servers/{}/swarm/nodes/remote1", local.id))
        .acting_as(&owner)
        .json(json!({}))
        .await
        .assert_status(202);
    queue.assert_pushed_times::<RunSwarmOperation>(1);
    Ok(())
}

#[laravel::test]
async fn the_panel_host_cannot_be_moved_to_another_cluster(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let local = member(&owner, "localhost", "127.0.0.1", "local1", true).await?;
    let remote = member(&owner, "remote", "10.0.0.2", "remote1", false).await?;
    let queue = queue::fake();

    app.post(format!("/servers/{}/swarm/joins", local.id))
        .acting_as(&owner)
        .json(json!({ "manager_server_id": remote.id }))
        .await
        .assert_forbidden();
    queue.assert_pushed_times::<RunSwarmOperation>(0);

    app.post(format!("/servers/{}/swarm/joins", remote.id))
        .acting_as(&owner)
        .json(json!({ "manager_server_id": local.id }))
        .await
        .assert_status(202);
    Ok(())
}

#[laravel::test]
async fn a_queued_leave_for_the_panel_host_runs_no_command(_app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let mut local = member(&owner, "localhost", "127.0.0.1", "local1", true).await?;
    // Unreachable, so the refresh after the refusal does not wait on a daemon.
    update!(local {
        agent_connected_at: None::<Timestamp>,
        last_heartbeat_at: None::<Timestamp>,
    })
    .await?;
    let broadcasts = broadcast::fake();

    RunSwarmOperation {
        operation_id: "op-panel".into(),
        user_id: owner.id,
        cluster_id: Some("c1".into()),
        operation: SwarmOperation::Leave {
            server_id: local.id,
            force: true,
        },
    }
    .handle()
    .await?;

    broadcasts.assert_broadcasted_where::<SwarmOperationChanged>(|event| {
        event.payload["phase"] == "failed" && event.payload["code"] == "hosts_panel"
    });
    assert_eq!(AgentCommand::query().count().await?, 0);
    let local = Server::find_or_fail(local.id).await?;
    assert_eq!(local.swarm_cluster_id.as_deref(), Some("c1"));
    Ok(())
}

fn node(id: &str, addr: &str, status: NodeState) -> SwarmNode {
    let mut node: SwarmNode = serde_json::from_value(json!({
        "id": id, "hostname": id, "role": "worker", "availability": "active", "status": "ready",
        "addr": addr, "leader": false, "reachability": null, "engine_version": "29.0.0",
        "labels": {}, "current": false,
    }))
    .expect("a swarm node");
    node.status = status;
    node
}

#[laravel::test]
async fn the_panel_node_is_recognised_by_id_or_live_address(_app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let servers = [
        member(&owner, "localhost", "10.0.0.1", "local1", true).await?,
        member(&owner, "remote", "10.0.0.2", "remote1", false).await?,
    ];

    assert!(is_panel_node(&servers, &node("local1", "", NodeState::Down)));
    assert!(is_panel_node(&servers, &node("new", "10.0.0.1", NodeState::Ready)));
    assert!(!is_panel_node(&servers, &node("ghost", "10.0.0.1", NodeState::Down)));
    assert!(!is_panel_node(&servers, &node("remote1", "10.0.0.2", NodeState::Ready)));
    Ok(())
}
