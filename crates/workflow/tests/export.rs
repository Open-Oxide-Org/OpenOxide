use serde_json::{Value, json};
use workflow::{EXPORT_SCHEMA_VERSION, ExportError, GraphError, WorkflowExport};

fn export() -> Value {
    json!({
        "schema_version": EXPORT_SCHEMA_VERSION,
        "name": "Nightly",
        "description": "Backs up",
        "trigger": { "kind": "webhook" },
        "graph": {
            "nodes": [
                { "id": "trigger", "config": { "kind": "trigger" } },
                { "id": "a", "config": { "kind": "backup_service", "service_id": 4 } },
                { "id": "b", "config": { "kind": "notify", "channel_id": 2, "title": "t", "message": "m" } },
            ],
            "edges": [
                { "source": "trigger", "target": "a", "port": "next" },
                { "source": "a", "target": "b", "port": "next" },
            ],
        },
    })
}

#[test]
fn an_export_round_trips_through_json() {
    let parsed = WorkflowExport::parse(export()).unwrap();
    let again = WorkflowExport::parse(serde_json::to_value(&parsed).unwrap()).unwrap();

    assert_eq!(parsed, again);
    assert_eq!(parsed.name, "Nightly");
}

#[test]
fn resources_lists_every_id_the_workflow_points_at() {
    let resources = WorkflowExport::parse(export()).unwrap().resources();

    assert_eq!(resources.services.into_iter().collect::<Vec<_>>(), vec![4]);
    assert_eq!(resources.channels.into_iter().collect::<Vec<_>>(), vec![2]);
    assert!(resources.servers.is_empty());
}

#[test]
fn a_cyclic_graph_is_refused() {
    let mut value = export();
    value["graph"]["edges"] = json!([
        { "source": "trigger", "target": "a", "port": "next" },
        { "source": "a", "target": "b", "port": "next" },
        { "source": "b", "target": "a", "port": "next" },
    ]);

    assert!(matches!(
        WorkflowExport::parse(value),
        Err(ExportError::Graph(GraphError::Cycle(_)))
    ));
}

#[test]
fn unknown_versions_fields_and_names_are_refused() {
    let mut value = export();
    value["schema_version"] = json!(99);
    assert_eq!(
        WorkflowExport::parse(value).unwrap_err(),
        ExportError::UnsupportedVersion { found: 99 }
    );

    let mut value = export();
    value["secret"] = json!("x");
    assert!(matches!(WorkflowExport::parse(value), Err(ExportError::Malformed(_))));

    let mut value = export();
    value["name"] = json!("   ");
    assert_eq!(WorkflowExport::parse(value).unwrap_err(), ExportError::InvalidName);

    assert!(matches!(
        WorkflowExport::parse(json!({ "name": "x" })),
        Err(ExportError::Malformed(_))
    ));
}
