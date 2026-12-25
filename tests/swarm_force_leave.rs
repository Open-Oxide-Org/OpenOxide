//! Leaving a Swarm from the node itself, with no manager answering.

use std::time::Duration;

use app::events::SwarmOperationChanged;
use app::jobs::{RunSwarmOperation, SwarmOperation};
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerStatus, ServerTransport, SwarmSnapshot, User,
};
use app::services::agent::seconds_ago;
use app::services::log_files::{self, LogKind};
use laravel::broadcast;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "User",
        email: email,
        password: "password123",
    })
    .await
}

fn node(id: &str, role: &str) -> Value {
    json!({
        "id": id, "hostname": id, "role": role, "availability": "active", "status": "ready",
        "addr": "10.0.0.1", "leader": false, "reachability": null, "engine_version": "29.0.0",
        "labels": {}, "current": false,
    })
}

/// A worker reachable through its agent, and its cluster's only manager, which is offline.
async fn cluster(owner: &User) -> laravel::Result<(Server, Server)> {
    let mut manager = create!(Server {
        user_id: owner.id,
        name: "manager",
        host: "10.0.0.1",
        status: ServerStatus::Offline,
        transport: ServerTransport::Agent,
    })
    .await?;
    update!(manager {
        swarm_state: Some("error"),
        swarm_role: Some("manager"),
        swarm_node_id: Some("m1"),
        swarm_cluster_id: Some("c1"),
    })
    .await?;
    let mut worker = create!(Server {
        user_id: owner.id,
        name: "fedora",
        host: "10.0.0.2",
        status: ServerStatus::Online,
        transport: ServerTransport::Agent,
    })
    .await?;
    update!(worker {
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now()),
        swarm_state: Some("pending"),
        swarm_role: Some("worker"),
        swarm_node_id: Some("w1"),
        swarm_cluster_id: Some("c1"),
        swarm_manager_server_id: Some(manager.id),
    })
    .await?;
    let state = json!({
        "status": {
            "state": "active", "active": true, "manager": true, "node_id": "m1", "node_addr": null,
            "nodes": 2, "managers": 1, "cluster_id": "c1", "error": null,
        },
        "nodes": [node("m1", "manager"), node("w1", "worker")],
        "nodes_error": null,
        "control_server_id": manager.id,
    })
    .to_string();
    create!(SwarmSnapshot {
        server_id: manager.id,
        state: Some(state.as_str()),
        synced_at: Some(seconds_ago(1)),
    })
    .await?;

    Ok((worker, manager))
}

/// Answers the worker's queued commands as its Docker daemon would, recording each command line.
async fn daemon(server_id: u64, ran: &mut Vec<String>) -> laravel::Result<()> {
    let mut left = false;
    loop {
        let queued = AgentCommand::query()
            .filter(AgentCommand::server_id.eq(server_id))
            .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
            .first()
            .await?;
        let Some(mut command) = queued else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        };
        let payload: Value = serde_json::from_str(&command.payload)?;
        let line = format!(
            "{} {}",
            payload["program"].as_str().unwrap_or_default(),
            payload["args"]
        );
        let output = if line.contains(r#""leave""#) {
            left = true;
            "Node left the swarm.".to_string()
        } else {
            let state = if left { "inactive" } else { "pending" };
            let node = if left { "" } else { "w1" };
            json!({ "LocalNodeState": state, "NodeID": node, "ControlAvailable": false }).to_string()
        };
        ran.push(line);
        let path = LogKind::AgentCommand.path(command.id);
        log_files::write(&path, &output).await?;
        update!(command {
            status: AgentCommandStatus::Succeeded,
            exit_code: Some(0),
            log_path: Some(path.as_str()),
        })
        .await?;
    }
}

#[laravel::test]
async fn another_user_cannot_force_a_server_out_of_its_swarm(app: Application) -> laravel::Result<()> {
    let owner = user("leave-owner@example.com").await?;
    let stranger = user("leave-stranger@example.com").await?;
    let (worker, _) = cluster(&owner).await?;

    app.delete(format!("/servers/{}/swarm?force=1", worker.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();

    let worker = Server::find_or_fail(worker.id).await?;
    assert_eq!(worker.swarm_cluster_id.as_deref(), Some("c1"));
    Ok(())
}

#[laravel::test]
async fn a_reachable_node_force_leaves_without_any_manager(_app: Application) -> laravel::Result<()> {
    let owner = user("leave-self@example.com").await?;
    let (worker, manager) = cluster(&owner).await?;
    let broadcasts = broadcast::fake();
    let mut ran = Vec::new();

    let operation = RunSwarmOperation {
        operation_id: "op-leave".into(),
        user_id: owner.id,
        cluster_id: Some("c1".into()),
        operation: SwarmOperation::Leave {
            server_id: worker.id,
            force: true,
        },
    };
    tokio::select! {
        done = operation.handle() => done?,
        stopped = daemon(worker.id, &mut ran) => stopped?,
    }

    assert!(
        ran.iter().any(|line| line.contains(r#""swarm","leave","--force""#)),
        "{ran:?}"
    );
    broadcasts.assert_broadcasted_where::<SwarmOperationChanged>(|event| {
        event.payload["phase"] == "completed" && event.payload["message"] == "fedora left the Swarm."
    });

    let worker = Server::find_or_fail(worker.id).await?;
    assert_eq!(worker.swarm_state, None);
    assert_eq!(worker.swarm_role, None);
    assert_eq!(worker.swarm_node_id, None);
    assert_eq!(worker.swarm_cluster_id, None);
    assert_eq!(worker.swarm_manager_server_id, None);

    let row = SwarmSnapshot::query()
        .filter(SwarmSnapshot::server_id.eq(manager.id))
        .first()
        .await?
        .expect("the manager's snapshot");
    let overview = row.overview().expect("a stored overview");
    assert_eq!(overview.status.nodes, 1);
    assert_eq!(overview.nodes.len(), 1);
    assert_eq!(overview.nodes[0].id, "m1");
    Ok(())
}
