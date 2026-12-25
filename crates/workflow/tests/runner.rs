use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::json;
use workflow::{
    ConditionOperator, DelayUnit, Edge, Node, NodeConfig, NodeExecutor, Port, RunStatus, StepResult, StepStatus,
    StepUpdate, WorkflowGraph, run,
};

/// Fails the nodes whose command contains `fail`, records what it was asked to run.
#[derive(Default)]
struct Recorder {
    executed: Mutex<Vec<String>>,
    updates: Mutex<Vec<StepUpdate>>,
    cancel_after: Option<usize>,
}

#[async_trait]
impl NodeExecutor for Recorder {
    async fn execute(&self, node_id: &str, config: &NodeConfig) -> StepResult {
        let NodeConfig::RunCommand { command, .. } = config else {
            return StepResult::succeeded("other");
        };
        self.executed.lock().unwrap().push(format!("{node_id}:{command}"));
        if command.contains("fail") {
            StepResult::failed("boom").with_exit_code(Some(1))
        } else {
            StepResult::succeeded(format!("out-{node_id}")).with_exit_code(Some(0))
        }
    }

    async fn step_changed(&self, update: &StepUpdate) {
        self.updates.lock().unwrap().push(update.clone());
    }

    async fn is_cancelled(&self) -> bool {
        self.cancel_after
            .is_some_and(|after| self.executed.lock().unwrap().len() >= after)
    }
}

fn node(id: &str, config: NodeConfig) -> Node {
    Node {
        id: id.to_string(),
        config,
        name: None,
        description: None,
        position: None,
    }
}

fn command(id: &str, command: &str) -> Node {
    node(
        id,
        NodeConfig::RunCommand {
            server_id: None,
            command: command.to_string(),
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

fn statuses(report: &workflow::RunReport) -> Vec<(&str, StepStatus)> {
    report
        .steps
        .iter()
        .map(|step| (step.node_id.as_str(), step.status))
        .collect()
}

#[tokio::test]
async fn runs_a_chain_with_templates() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "echo {{trigger.name}}"),
            command("b", "echo {{steps.a.output}}"),
        ],
        edges: vec![edge("t", "a", Port::Next), edge("a", "b", Port::Next)],
    };
    let executor = Recorder::default();

    let report = run(&graph, json!({ "name": "world" }), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(
        *executor.executed.lock().unwrap(),
        vec!["a:echo world".to_string(), "b:echo out-a".to_string()]
    );
    assert!(report.steps.iter().all(|step| step.status == StepStatus::Succeeded));
}

#[tokio::test]
async fn condition_follows_only_the_matching_branch() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "work"),
            node(
                "check",
                NodeConfig::Condition {
                    left: "{{steps.a.exit_code}}".into(),
                    operator: ConditionOperator::ExitCodeZero,
                    right: String::new(),
                },
            ),
            command("yes", "on-true"),
            command("no", "on-false"),
        ],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("a", "check", Port::Next),
            edge("check", "yes", Port::True),
            edge("check", "no", Port::False),
        ],
    };
    let executor = Recorder::default();

    let report = run(&graph, json!({}), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    let by_id = statuses(&report);
    assert!(by_id.contains(&("yes", StepStatus::Succeeded)));
    assert!(by_id.contains(&("no", StepStatus::Skipped)));
}

async fn condition_holds(operator: ConditionOperator, left: &str, right: &str) -> bool {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node(
                "check",
                NodeConfig::Condition {
                    left: left.into(),
                    operator,
                    right: right.into(),
                },
            ),
            command("yes", "on-true"),
            command("no", "on-false"),
        ],
        edges: vec![
            edge("t", "check", Port::Next),
            edge("check", "yes", Port::True),
            edge("check", "no", Port::False),
        ],
    };
    let report = run(&graph, json!({}), &Recorder::default()).await.unwrap();
    statuses(&report).contains(&("yes", StepStatus::Succeeded))
}

#[tokio::test]
async fn every_condition_operator_decides_as_named() {
    use ConditionOperator::*;
    let cases = [
        (Equals, " ok ", "ok", true),
        (NotEquals, "ok", "ok", false),
        (Contains, "disk is full", "full", true),
        (NonEmpty, "  ", "", false),
        (Empty, "  ", "", true),
        (Empty, "x", "", false),
        (StartsWith, "ERROR: boom", "ERROR", true),
        (StartsWith, "fine ERROR", "ERROR", false),
        (EndsWith, "done.\n", "done.", true),
        (EndsWith, "done. not", "done.", false),
        (GreaterThan, "12", "9", true),
        (GreaterThan, "9", "12", false),
        (LessThan, "80.5", "90", true),
        (LessThan, "abc", "90", false),
        (GreaterThan, "", "1", false),
    ];
    for (operator, left, right, expected) in cases {
        assert_eq!(
            condition_holds(operator, left, right).await,
            expected,
            "{operator:?} on {left:?} vs {right:?}"
        );
    }
}

#[tokio::test]
async fn failure_follows_the_error_edge_and_the_run_succeeds() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "fail"),
            command("ok", "on-next"),
            command("recover", "on-error"),
        ],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("a", "ok", Port::Next),
            edge("a", "recover", Port::Error),
        ],
    };
    let executor = Recorder::default();

    let report = run(&graph, json!({}), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    let by_id = statuses(&report);
    assert!(by_id.contains(&("a", StepStatus::Failed)));
    assert!(by_id.contains(&("recover", StepStatus::Succeeded)));
    assert!(by_id.contains(&("ok", StepStatus::Skipped)));
}

#[tokio::test]
async fn unhandled_failure_stops_the_run() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "fail"),
            command("b", "never"),
        ],
        edges: vec![edge("t", "a", Port::Next), edge("a", "b", Port::Next)],
    };
    let executor = Recorder::default();

    let report = run(&graph, json!({}), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(statuses(&report)[2], ("b", StepStatus::Skipped));
    assert_eq!(executor.executed.lock().unwrap().len(), 1);
    let failed = report.steps.iter().find(|step| step.node_id == "a").unwrap();
    assert_eq!(failed.exit_code, Some(1));
    assert_eq!(failed.port, Some(Port::Error));
}

#[tokio::test]
async fn a_join_runs_once_after_both_branches() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "a"),
            command("b", "b"),
            command("join", "join"),
        ],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("t", "b", Port::Next),
            edge("a", "join", Port::Next),
            edge("b", "join", Port::Next),
        ],
    };
    let executor = Recorder::default();

    run(&graph, json!({}), &executor).await.unwrap();

    let executed = executor.executed.lock().unwrap();
    assert_eq!(executed.iter().filter(|entry| entry.starts_with("join")).count(), 1);
    assert_eq!(executed.last().unwrap(), "join:join");
}

#[tokio::test]
async fn cancelling_skips_what_is_left() {
    let graph = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a", "a"), command("b", "b")],
        edges: vec![edge("t", "a", Port::Next), edge("a", "b", Port::Next)],
    };
    let executor = Recorder {
        cancel_after: Some(1),
        ..Recorder::default()
    };

    let report = run(&graph, json!({}), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Cancelled);
    assert_eq!(statuses(&report)[2], ("b", StepStatus::Skipped));
}

#[tokio::test(start_paused = true)]
async fn delay_waits_for_its_duration() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node(
                "wait",
                NodeConfig::Delay {
                    amount: 2,
                    unit: DelayUnit::Minutes,
                },
            ),
        ],
        edges: vec![edge("t", "wait", Port::Next)],
    };
    let started = tokio::time::Instant::now();

    let report = run(&graph, json!({}), &Recorder::default()).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    assert!(started.elapsed() >= std::time::Duration::from_secs(120));
}

#[tokio::test]
async fn reports_every_step_transition() {
    let graph = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a", "a")],
        edges: vec![edge("t", "a", Port::Next)],
    };
    let executor = Recorder::default();

    run(&graph, json!({}), &executor).await.unwrap();

    let updates: Vec<_> = executor
        .updates
        .lock()
        .unwrap()
        .iter()
        .map(|update| (update.node_id.clone(), update.status))
        .collect();
    assert_eq!(
        updates,
        vec![
            ("t".to_string(), StepStatus::Running),
            ("t".to_string(), StepStatus::Succeeded),
            ("a".to_string(), StepStatus::Running),
            ("a".to_string(), StepStatus::Succeeded),
        ]
    );
}

#[tokio::test]
async fn an_invalid_graph_does_not_run() {
    let graph = WorkflowGraph {
        nodes: vec![command("a", "a")],
        edges: vec![],
    };
    assert!(run(&graph, json!({}), &Recorder::default()).await.is_err());
}
