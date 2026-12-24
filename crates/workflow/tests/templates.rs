use workflow::{TemplateError, TemplateId, WorkflowExport};

#[test]
fn every_template_builds_a_valid_graph() {
    for id in TemplateId::ALL {
        let export = id.build(Some(7)).expect("template should build");
        export.validate().unwrap_or_else(|error| panic!("{id:?}: {error}"));
        assert_eq!(export.name, id.info().name);
        assert!(export.graph.trigger().is_some());
        assert!(export.graph.nodes.iter().all(|node| node.position.is_some()));
    }
}

#[test]
fn templates_that_need_a_service_refuse_to_build_without_one() {
    for id in TemplateId::ALL {
        let built = id.build(None);
        if id.info().needs_service {
            assert_eq!(built.unwrap_err(), TemplateError::ServiceRequired);
        } else {
            assert!(built.is_ok());
            assert!(built.unwrap().resources().is_empty());
        }
    }
}

#[test]
fn the_service_goes_into_the_template_nodes() {
    let export = TemplateId::NightlyServiceBackup.build(Some(42)).unwrap();

    assert_eq!(export.resources().services.into_iter().collect::<Vec<_>>(), vec![42]);
}

#[test]
fn the_catalog_has_unique_ids_and_names() {
    let mut names: Vec<_> = TemplateId::ALL.iter().map(|id| id.info().name).collect();
    names.sort_unstable();
    names.dedup();

    assert_eq!(names.len(), TemplateId::ALL.len());
    assert_eq!(
        serde_json::to_value(TemplateId::HttpHealthCheck).unwrap(),
        serde_json::json!("http_health_check")
    );
}

#[test]
fn a_built_template_survives_an_export_round_trip() {
    let export = TemplateId::WebhookRollingRestart.build(Some(3)).unwrap();
    let parsed = WorkflowExport::parse(serde_json::to_value(&export).unwrap()).unwrap();

    assert_eq!(parsed, export);
}
