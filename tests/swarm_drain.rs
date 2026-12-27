//! What a drain would do to the services on a node.

use app::models::{Server, User};
use app::services::swarm::drain::{
    DrainCategory, DrainPreview, PanelService, ServiceDrain, ServiceFacts, drain_preview, preview,
};
use app::services::swarm::{NodeState, SwarmNode};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

fn node(id: &str, role: &str, availability: &str) -> SwarmNode {
    serde_json::from_value(json!({
        "id": id, "hostname": format!("host-{id}"), "status": NodeState::Ready, "role": role,
        "availability": availability, "addr": "10.0.0.9", "leader": false, "reachability": null,
        "engine_version": "29", "labels": {}, "current": false,
    }))
    .unwrap()
}

fn cluster() -> Vec<SwarmNode> {
    vec![node("a", "manager", "active"), node("b", "worker", "active")]
}

fn inspected(name: &str, constraints: &[&str], mounts: Value) -> Value {
    json!({ "Spec": {
        "Name": name,
        "Labels": { "com.docker.stack.namespace": name },
        "Mode": { "Replicated": { "Replicas": 1 } },
        "TaskTemplate": {
            "ContainerSpec": { "Mounts": mounts },
            "Placement": { "Constraints": constraints },
        },
    }})
}

fn running(name: &str, constraints: &[&str], mounts: Value) -> ServiceFacts {
    ServiceFacts::from_inspect(&inspected(name, constraints, mounts), true)
}

fn panel(stack: &str, database: bool, pinned_here: bool) -> PanelService {
    PanelService {
        id: 7,
        stack: stack.to_string(),
        database,
        pinned_here,
    }
}

fn only(preview: &DrainPreview) -> &ServiceDrain {
    assert_eq!(preview.services.len(), 1, "{:?}", preview.services);
    &preview.services[0]
}

#[test]
fn a_stateless_service_moves_to_another_node() {
    let nodes = cluster();
    let result = preview(&nodes[1], &nodes, &[running("web", &[], json!([]))], &[]);

    assert_eq!(only(&result).category, DrainCategory::WillReschedule);
    assert!(!only(&result).stops);
    assert_eq!((result.schedulable_nodes_left, result.warning), (1, None));
}

#[test]
fn a_service_only_this_node_satisfies_goes_pending() {
    let nodes = cluster();
    for constraint in ["node.id == b", "node.hostname==HOST-B", "node.role == worker"] {
        let result = preview(&nodes[1], &nodes, &[running("web", &[constraint], json!([]))], &[]);

        assert_eq!(only(&result).category, DrainCategory::WillGoPending, "{constraint}");
        assert!(only(&result).stops);
    }
}

#[test]
fn a_replica_limit_leaves_the_overflow_pending() {
    let nodes = cluster();
    let mut service = running("web", &[], json!([]));
    service.replicas = 3;
    service.max_replicas_per_node = Some(2);

    let result = preview(&nodes[1], &nodes, &[service], &[]);

    assert_eq!(only(&result).category, DrainCategory::WillGoPending);
    assert!(
        only(&result).reason.contains("at most 2 of 3"),
        "{}",
        only(&result).reason
    );
}

#[test]
fn a_database_and_a_volume_hold_data() {
    let nodes = cluster();
    let volume = json!([{ "Type": "volume", "Source": "data", "Target": "/data" }]);
    let services = [running("db", &[], json!([])), running("files", &[], volume)];

    let result = preview(&nodes[1], &nodes, &services, &[panel("db", true, false)]);

    let categories: Vec<_> = result.services.iter().map(|service| service.category).collect();
    assert_eq!(categories, [DrainCategory::HoldsData, DrainCategory::HoldsData]);
    assert_eq!(result.services[0].service_id, Some(7));
    assert!(result.services[1].reason.contains("/data"));
    assert!(result.services.iter().all(|service| !service.stops));
}

#[test]
fn pinned_data_is_listed_even_without_a_running_task() {
    let nodes = cluster();
    let service = ServiceFacts::from_inspect(&inspected("db", &["node.hostname == host-b"], json!([])), false);

    let result = preview(&nodes[1], &nodes, &[service], &[panel("db", false, true)]);

    assert_eq!(only(&result).category, DrainCategory::HoldsData);
    assert!(only(&result).stops);
}

#[test]
fn services_elsewhere_and_the_docker_socket_are_ignored() {
    let nodes = cluster();
    let elsewhere = ServiceFacts::from_inspect(&inspected("other", &[], json!([])), false);
    let socket = json!([{ "Type": "bind", "Source": "/var/run/docker.sock", "Target": "/var/run/docker.sock" }]);

    let result = preview(&nodes[1], &nodes, &[elsewhere, running("agent", &[], socket)], &[]);

    assert_eq!(only(&result).category, DrainCategory::WillReschedule);
}

#[test]
fn draining_the_last_schedulable_node_warns() {
    let nodes = [node("a", "manager", "drain"), node("b", "worker", "active")];

    let result = preview(&nodes[1], &nodes, &[running("web", &[], json!([]))], &[]);

    assert_eq!(result.schedulable_nodes_left, 0);
    assert!(result.warning.as_deref().is_some_and(|text| text.contains("host-b")));
    assert_eq!(only(&result).category, DrainCategory::WillGoPending);
}

#[test]
fn concealing_drops_names_and_ids() {
    let nodes = cluster();
    let mut result = preview(
        &nodes[1],
        &nodes,
        &[running("db", &[], json!([]))],
        &[panel("db", true, false)],
    );

    result.conceal();

    assert_eq!((only(&result).name.as_deref(), only(&result).service_id), (None, None));
}

#[laravel::test]
async fn an_unknown_cluster_is_refused(_app: Application) -> laravel::Result<()> {
    let error = drain_preview("missing", "a").await.unwrap_err();
    assert!(error.contains("No server"), "{error}");
    Ok(())
}

#[laravel::test]
async fn the_endpoint_needs_access_and_a_swarm_member(app: Application) -> laravel::Result<()> {
    let mut users = Vec::new();
    for email in ["owner@example.com", "stranger@example.com"] {
        users.push(
            create!(User {
                name: "Drain",
                email: email,
                password: "password123",
            })
            .await?,
        );
    }
    let server = create!(Server {
        user_id: users[0].id,
        name: "lonely",
        host: "10.0.0.2",
    })
    .await?;
    let url = format!("/servers/{}/swarm/nodes/a/drain-preview", server.id);

    app.get(&url).acting_as(&users[1]).await.assert_forbidden();
    app.get(&url).acting_as(&users[0]).await.assert_unprocessable();
    Ok(())
}
