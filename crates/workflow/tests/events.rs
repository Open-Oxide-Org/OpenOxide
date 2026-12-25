use serde_json::json;
use workflow::{
    DeployOutcome, EventScope, EventSubject, MAX_SUBWORKFLOW_DEPTH, NestingError, NodeConfig, NodeKind, Port,
    ServiceAction, WorkflowEvent, WorkflowTrigger, check_nesting,
};

fn subject(service: u64, server: u64, project: u64) -> EventSubject {
    EventSubject {
        service_id: Some(service),
        server_id: Some(server),
        project_id: Some(project),
    }
}

fn deploy(succeeded: bool) -> WorkflowEvent {
    WorkflowEvent::DeployFinished {
        subject: subject(7, 2, 3),
        deployment_id: 11,
        succeeded,
        summary: "done".into(),
    }
}

#[test]
fn deploy_trigger_filters_on_outcome_and_scope() {
    let any = WorkflowTrigger::DeployFinished {
        outcome: DeployOutcome::Any,
        scope: EventScope::default(),
    };
    let failed_only = WorkflowTrigger::DeployFinished {
        outcome: DeployOutcome::Failed,
        scope: EventScope::default(),
    };
    let other_service = WorkflowTrigger::DeployFinished {
        outcome: DeployOutcome::Any,
        scope: EventScope {
            service_id: Some(8),
            ..EventScope::default()
        },
    };
    let this_project = WorkflowTrigger::DeployFinished {
        outcome: DeployOutcome::Succeeded,
        scope: EventScope {
            project_id: Some(3),
            ..EventScope::default()
        },
    };

    assert!(deploy(true).matches(&any));
    assert!(deploy(false).matches(&any));
    assert!(deploy(false).matches(&failed_only));
    assert!(!deploy(true).matches(&failed_only));
    assert!(!deploy(true).matches(&other_service));
    assert!(deploy(true).matches(&this_project));
    assert!(!deploy(false).matches(&this_project));
}

#[test]
fn an_event_only_starts_triggers_of_its_own_kind() {
    let push = WorkflowEvent::GitPush {
        subject: subject(7, 2, 3),
        branch: "main".into(),
        commit: None,
    };
    let any_push = WorkflowTrigger::GitPush {
        branch: None,
        scope: EventScope::default(),
    };
    let develop_push = WorkflowTrigger::GitPush {
        branch: Some("develop".into()),
        scope: EventScope::default(),
    };

    assert!(push.matches(&any_push));
    assert!(!push.matches(&develop_push));
    assert!(!push.matches(&WorkflowTrigger::Manual));
    assert!(!push.matches(&WorkflowTrigger::ServiceDown {
        scope: EventScope::default()
    }));
}

#[test]
fn server_offline_matches_one_server_or_any() {
    let offline = WorkflowEvent::ServerOffline {
        server_id: 4,
        reason: "no heartbeat".into(),
    };

    assert!(offline.matches(&WorkflowTrigger::ServerOffline { server_id: None }));
    assert!(offline.matches(&WorkflowTrigger::ServerOffline { server_id: Some(4) }));
    assert!(!offline.matches(&WorkflowTrigger::ServerOffline { server_id: Some(5) }));
}

#[test]
fn service_down_and_backup_failed_respect_the_scope() {
    let down = WorkflowEvent::ServiceDown {
        subject: subject(7, 2, 3),
        reason: "failed".into(),
    };
    let backup = WorkflowEvent::BackupFailed {
        subject: subject(7, 2, 3),
        backup_id: 9,
        output: "no space".into(),
    };
    let on_server_2 = EventScope {
        server_id: Some(2),
        ..EventScope::default()
    };
    let on_server_3 = EventScope {
        server_id: Some(3),
        ..EventScope::default()
    };

    assert!(down.matches(&WorkflowTrigger::ServiceDown {
        scope: on_server_2.clone()
    }));
    assert!(!down.matches(&WorkflowTrigger::ServiceDown {
        scope: on_server_3.clone()
    }));
    assert!(backup.matches(&WorkflowTrigger::BackupFailed { scope: on_server_2 }));
    assert!(!backup.matches(&WorkflowTrigger::BackupFailed { scope: on_server_3 }));
}

#[test]
fn payload_is_what_templates_read() {
    let payload = deploy(false).payload();

    assert_eq!(payload["event"], "deploy_finished");
    assert_eq!(payload["service_id"], 7);
    assert_eq!(payload["status"], "failed");
    assert_eq!(payload["deployment_id"], 11);
}

#[test]
fn triggers_round_trip_with_flattened_scope() {
    let trigger: WorkflowTrigger =
        serde_json::from_value(json!({ "kind": "deploy_finished", "outcome": "failed", "service_id": 7 })).unwrap();
    assert_eq!(
        trigger,
        WorkflowTrigger::DeployFinished {
            outcome: DeployOutcome::Failed,
            scope: EventScope {
                service_id: Some(7),
                ..EventScope::default()
            },
        }
    );
    assert_eq!(
        serde_json::to_value(&trigger).unwrap(),
        json!({ "kind": "deploy_finished", "outcome": "failed", "service_id": 7 })
    );

    let bare: WorkflowTrigger = serde_json::from_value(json!({ "kind": "service_down" })).unwrap();
    assert_eq!(
        bare,
        WorkflowTrigger::ServiceDown {
            scope: EventScope::default()
        }
    );
}

#[test]
fn infrastructure_nodes_parse_and_expose_error_ports() {
    let control: NodeConfig =
        serde_json::from_value(json!({ "kind": "service_control", "service_id": 1, "action": "restart" })).unwrap();
    assert_eq!(
        control,
        NodeConfig::ServiceControl {
            service_id: 1,
            action: ServiceAction::Restart
        }
    );
    let scale: NodeConfig =
        serde_json::from_value(json!({ "kind": "swarm_scale", "service_id": 1, "replicas": 3 })).unwrap();
    assert_eq!(scale.kind(), NodeKind::SwarmScale);
    let backup: NodeConfig = serde_json::from_value(json!({ "kind": "backup_service", "service_id": 1 })).unwrap();
    let sub: NodeConfig = serde_json::from_value(json!({ "kind": "run_workflow", "workflow_id": 5 })).unwrap();

    for config in [&control, &scale, &backup, &sub] {
        assert_eq!(config.ports(), &[Port::Next, Port::Error]);
    }
    assert!(
        serde_json::from_value::<NodeConfig>(
            json!({ "kind": "service_control", "service_id": 1, "action": "explode" })
        )
        .is_err()
    );
}

#[test]
fn nesting_refuses_cycles_and_excess_depth() {
    assert_eq!(check_nesting(&[], 1), Ok(()));
    assert_eq!(check_nesting(&[1, 2], 3), Ok(()));
    assert_eq!(check_nesting(&[1, 2], 1), Err(NestingError::Cycle(1)));
    assert_eq!(check_nesting(&[1, 2], 2), Err(NestingError::Cycle(2)));

    let full: Vec<u64> = (1..=MAX_SUBWORKFLOW_DEPTH as u64).collect();
    assert_eq!(check_nesting(&full, 99), Err(NestingError::TooDeep));
    assert_eq!(check_nesting(&full[..full.len() - 1], 99), Ok(()));
}
