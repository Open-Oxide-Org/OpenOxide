use workflow::{NodeConfig, WorkflowGraph};

#[test]
fn blank_text_fields_may_arrive_as_null() {
    let graph: WorkflowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            { "id": "trigger", "config": { "kind": "trigger" } },
            { "id": "cmd", "config": { "kind": "run_command", "server_id": 1, "command": null } },
            { "id": "web", "config": { "kind": "http_request", "method": "get", "url": null, "headers": {}, "body": null } },
            { "id": "check", "config": { "kind": "condition", "left": null, "operator": "non_empty", "right": null } },
            { "id": "tell", "config": { "kind": "notify", "channel_id": null, "title": null, "message": null } }
        ],
        "edges": []
    }))
    .expect("null text reads as blank");

    assert!(graph.validate().is_ok());
    let NodeConfig::Condition { left, right, .. } = &graph.node("check").unwrap().config else {
        panic!("not a condition");
    };
    assert_eq!((left.as_str(), right.as_str()), ("", ""));
}
