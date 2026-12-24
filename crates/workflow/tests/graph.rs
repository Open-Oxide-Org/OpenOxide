use workflow::{
    ConditionOperator, DelayUnit, Edge, GraphError, Node, NodeConfig, Port, WorkflowGraph, WorkflowTrigger,
};

fn node(id: &str, config: NodeConfig) -> Node {
    Node {
        id: id.to_string(),
        config,
        name: None,
        description: None,
        position: None,
    }
}

fn command(id: &str) -> Node {
    node(
        id,
        NodeConfig::RunCommand {
            server_id: None,
            command: "true".to_string(),
            timeout_secs: 30,
        },
    )
}

fn edge(source: &str, target: &str, port: Port) -> Edge {
    Edge {
        source: source.to_string(),
        target: target.to_string(),
        port,
    }
}

#[test]
fn starter_graph_is_valid() {
    assert_eq!(WorkflowGraph::starter().validate(), Ok(()));
}

#[test]
fn needs_exactly_one_trigger() {
    let none = WorkflowGraph {
        nodes: vec![command("a")],
        edges: vec![],
    };
    assert_eq!(none.validate(), Err(GraphError::NoTrigger));

    let two = WorkflowGraph {
        nodes: vec![node("t1", NodeConfig::Trigger), node("t2", NodeConfig::Trigger)],
        edges: vec![],
    };
    assert_eq!(two.validate(), Err(GraphError::MultipleTriggers));
}

#[test]
fn rejects_duplicate_ids_unknown_nodes_and_trigger_targets() {
    let duplicate = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a"), command("a")],
        edges: vec![],
    };
    assert_eq!(duplicate.validate(), Err(GraphError::DuplicateNode("a".into())));

    let unknown = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger)],
        edges: vec![edge("t", "ghost", Port::Next)],
    };
    assert_eq!(unknown.validate(), Err(GraphError::UnknownNode("ghost".into())));

    let into_trigger = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a")],
        edges: vec![edge("a", "t", Port::Next)],
    };
    assert_eq!(into_trigger.validate(), Err(GraphError::TriggerHasIncoming));
}

#[test]
fn ports_must_exist_on_the_source_node() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node(
                "wait",
                NodeConfig::Delay {
                    amount: 1,
                    unit: DelayUnit::Seconds,
                },
            ),
            command("a"),
        ],
        edges: vec![edge("t", "wait", Port::Next), edge("wait", "a", Port::Error)],
    };
    assert_eq!(
        graph.validate(),
        Err(GraphError::InvalidPort {
            node: "wait".into(),
            port: Port::Error
        })
    );
}

#[test]
fn detects_cycles() {
    let graph = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a"), command("b")],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("a", "b", Port::Next),
            edge("b", "a", Port::Next),
        ],
    };
    assert!(matches!(graph.validate(), Err(GraphError::Cycle(_))));

    let self_loop = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a")],
        edges: vec![edge("t", "a", Port::Next), edge("a", "a", Port::Error)],
    };
    assert!(matches!(self_loop.validate(), Err(GraphError::Cycle(_))));
}

#[test]
fn orders_nodes_after_the_nodes_leading_to_them() {
    let graph = WorkflowGraph {
        nodes: vec![
            command("join"),
            node("t", NodeConfig::Trigger),
            command("a"),
            command("b"),
        ],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("t", "b", Port::Next),
            edge("a", "join", Port::Next),
            edge("b", "join", Port::Next),
        ],
    };
    let order = graph.topological_order().unwrap();
    let at = |id: &str| order.iter().position(|candidate| *candidate == id).unwrap();
    assert!(at("t") < at("a") && at("t") < at("b"));
    assert!(at("a") < at("join") && at("b") < at("join"));
}

#[test]
fn node_configs_use_snake_case_kinds() {
    let json = serde_json::json!({
        "id": "check",
        "config": { "kind": "condition", "left": "{{steps.a.exit_code}}", "operator": "exit_code_zero" }
    });
    let parsed: Node = serde_json::from_value(json).unwrap();
    assert_eq!(
        parsed.config,
        NodeConfig::Condition {
            left: "{{steps.a.exit_code}}".into(),
            operator: ConditionOperator::ExitCodeZero,
            right: String::new(),
        }
    );

    let http: NodeConfig =
        serde_json::from_value(serde_json::json!({ "kind": "http_request", "url": "https://example.com" })).unwrap();
    assert!(matches!(http, NodeConfig::HttpRequest { .. }));
}

#[test]
fn triggers_serialize_with_a_kind_tag() {
    let schedule = WorkflowTrigger::Schedule {
        cron: "*/5 * * * *".into(),
        timezone: Some("Europe/Berlin".into()),
    };
    let value = serde_json::to_value(&schedule).unwrap();
    assert_eq!(value["kind"], "schedule");
    assert_eq!(serde_json::from_value::<WorkflowTrigger>(value).unwrap(), schedule);
    assert_eq!(
        serde_json::to_value(WorkflowTrigger::Webhook).unwrap()["kind"],
        "webhook"
    );
    assert_eq!(WorkflowTrigger::default(), WorkflowTrigger::Manual);
}

#[test]
fn node_name_and_description_round_trip() {
    let mut named = command("build");
    named.name = Some("Build image".into());
    named.description = Some("Compiles the release image".into());

    let json = serde_json::to_string(&named).unwrap();
    let back: Node = serde_json::from_str(&json).unwrap();
    assert_eq!(back, named);

    let plain = serde_json::to_value(command("plain")).unwrap();
    assert!(plain.get("name").is_none() && plain.get("description").is_none());
}

#[test]
fn node_without_name_or_description_still_deserializes() {
    let node: Node =
        serde_json::from_str(r#"{"id":"a","config":{"kind":"delay","amount":1,"unit":"seconds"}}"#).unwrap();
    assert_eq!((node.name, node.description), (None, None));
}
