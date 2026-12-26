//! Which cluster node a saved data pin means.

use app::services::deploy::swarm::settings::SwarmSettings;
use app::services::swarm::{NodeState, SwarmNode};
use serde_json::json;

fn node(id: &str, hostname: &str, status: NodeState) -> SwarmNode {
    serde_json::from_value(json!({
        "id": id, "hostname": hostname, "status": status, "role": "worker", "availability": "active",
        "addr": "10.0.0.9", "leader": false, "reachability": null, "engine_version": "29", "labels": {},
        "current": false,
    }))
    .unwrap()
}

fn ready(id: &str, hostname: &str) -> SwarmNode {
    node(id, hostname, NodeState::Ready)
}

fn pin(value: serde_json::Value) -> SwarmSettings {
    SwarmSettings::from_json(&value.to_string()).unwrap()
}

fn meant<'a>(settings: &SwarmSettings, nodes: &'a [SwarmNode], server_node: Option<&str>) -> Option<&'a str> {
    settings.pinned_in(nodes, server_node).map(|node| node.id.as_str())
}

#[test]
fn an_id_wins_over_a_hostname_two_nodes_share() {
    let nodes = [ready("a", "ubuntu"), ready("b", "ubuntu")];
    let by_id = pin(json!({"pinned_node": "ubuntu", "pinned_node_id": "b"}));
    assert_eq!(meant(&by_id, &nodes, None), Some("b"));
    assert!(by_id.pins("b", "ubuntu") && !by_id.pins("a", "ubuntu"));
}

#[test]
fn a_hostname_only_pin_still_reads_and_is_never_guessed() {
    let old = pin(json!({"pinned_node": "ubuntu"}));
    assert_eq!(old.to_json(), r#"{"pinned_node":"ubuntu"}"#);
    assert_eq!(meant(&old, &[ready("a", "ubuntu")], None), Some("a"));
    assert_eq!(
        meant(&old, &[ready("a", "ubuntu"), ready("b", "ubuntu")], Some("b")),
        None
    );
    assert!(old.pins("any", "UBUNTU"));
}

#[test]
fn a_node_that_joined_again_is_followed_by_its_server() {
    let saved = pin(json!({"pinned_node": "ubuntu", "pinned_node_id": "old", "pinned_server_id": 7}));
    let nodes = [ready("other", "ubuntu"), ready("new", "ubuntu")];
    assert_eq!(meant(&saved, &nodes, Some("new")), Some("new"));
    // Without the server's node, a namesake is not taken for it.
    assert_eq!(meant(&saved, &nodes[..1], None), None);

    let stale = [node("old", "ubuntu", NodeState::Down), ready("new", "ubuntu")];
    assert_eq!(meant(&saved, &stale, Some("new")), Some("new"));
    assert_eq!(meant(&saved, &stale, Some("old")), Some("old"));

    // A server moved elsewhere does not take the data with it while its old node is up.
    let alive = [ready("old", "ubuntu"), ready("new", "ubuntu")];
    assert_eq!(meant(&saved, &alive, Some("new")), Some("old"));
}

#[test]
fn a_pin_without_a_server_follows_only_a_unique_hostname() {
    let saved = pin(json!({"pinned_node": "db-1", "pinned_node_id": "old"}));
    assert_eq!(meant(&saved, &[ready("new", "db-1")], None), Some("new"));
    assert_eq!(meant(&saved, &[ready("n1", "db-1"), ready("n2", "db-1")], None), None);
    assert!(!pin(json!({"pinned_node_id": "old"})).pins("old", "db-1"));
}
