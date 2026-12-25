use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use workflow::{
    Checkpoint, DelayUnit, Edge, Node, NodeConfig, NodeExecutor, Outcome, Port, RunStatus, StepResult, StepStatus,
    StepUpdate, WorkflowGraph, run, run_from,
};

/// Yields delays over ten seconds and records what ran.
#[derive(Default)]
struct Worker {
    executed: Mutex<Vec<String>>,
    updates: Mutex<Vec<(String, StepStatus)>>,
}

#[async_trait]
impl NodeExecutor for Worker {
    async fn execute(&self, node_id: &str, config: &NodeConfig) -> StepResult {
        let NodeConfig::RunCommand { command, .. } = config else {
            return StepResult::succeeded("other");
        };
        self.executed.lock().unwrap().push(format!("{node_id}:{command}"));
        StepResult::succeeded(format!("out-{node_id}"))
    }

    async fn step_changed(&self, update: &StepUpdate) {
        self.updates
            .lock()
            .unwrap()
            .push((update.node_id.clone(), update.status));
    }

    fn delay_limit(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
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

fn command(id: &str, text: &str) -> Node {
    node(
        id,
        NodeConfig::RunCommand {
            server_id: None,
            command: text.to_string(),
            timeout_secs: 30,
        },
    )
}

fn edge(source: &str, target: &str) -> Edge {
    Edge {
        source: source.to_string(),
        target: target.to_string(),
        port: Port::Next,
    }
}

fn delayed_graph(minutes: u64) -> WorkflowGraph {
    WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("before", "echo before"),
            node(
                "wait",
                NodeConfig::Delay {
                    amount: minutes,
                    unit: DelayUnit::Minutes,
                },
            ),
            command("after", "echo {{steps.before.output}} {{trigger.who}}"),
        ],
        edges: vec![edge("t", "before"), edge("before", "wait"), edge("wait", "after")],
    }
}

#[tokio::test]
async fn a_long_delay_parks_the_run_with_a_checkpoint() {
    let worker = Worker::default();

    let outcome = run_from(&delayed_graph(5), json!({ "who": "me" }), None, &worker)
        .await
        .unwrap();

    let Outcome::Waiting(waiting) = outcome else {
        panic!("the delay should park the run");
    };
    assert_eq!(waiting.node_id, "wait");
    assert_eq!(waiting.seconds, 300);
    assert_eq!(waiting.checkpoint.steps.len(), 2);
    assert_eq!(*worker.executed.lock().unwrap(), vec!["before:echo before".to_string()]);
    assert_eq!(
        worker.updates.lock().unwrap().last(),
        Some(&("wait".to_string(), StepStatus::Waiting))
    );
}

#[tokio::test]
async fn a_checkpoint_survives_serialization_and_resumes_after_the_delay() {
    let graph = delayed_graph(5);
    let trigger = json!({ "who": "me" });
    let Outcome::Waiting(waiting) = run_from(&graph, trigger.clone(), None, &Worker::default())
        .await
        .unwrap()
    else {
        panic!("parked");
    };
    let stored = serde_json::to_string(&waiting.checkpoint).unwrap();
    let restored: Checkpoint = serde_json::from_str(&stored).unwrap();

    // A new worker, as after a panel restart: nothing of the first one is left.
    let worker = Worker::default();
    let Outcome::Finished(report) = run_from(&graph, trigger, Some(restored), &worker).await.unwrap() else {
        panic!("resumed run should finish");
    };

    assert_eq!(report.status, RunStatus::Succeeded);
    let steps: Vec<_> = report
        .steps
        .iter()
        .map(|step| (step.node_id.as_str(), step.status))
        .collect();
    assert_eq!(
        steps,
        vec![
            ("t", StepStatus::Succeeded),
            ("before", StepStatus::Succeeded),
            ("wait", StepStatus::Succeeded),
            ("after", StepStatus::Succeeded),
        ]
    );
    assert_eq!(
        *worker.executed.lock().unwrap(),
        vec!["after:echo out-before me".to_string()]
    );
}

#[tokio::test]
async fn a_short_delay_is_waited_in_place() {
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
            command("after", "go"),
        ],
        edges: vec![edge("t", "wait"), edge("wait", "after")],
    };

    let outcome = run_from(&graph, json!({}), None, &Worker::default()).await.unwrap();

    assert!(matches!(outcome, Outcome::Finished(report) if report.status == RunStatus::Succeeded));
}

#[tokio::test(start_paused = true)]
async fn run_waits_out_long_delays_for_executors_that_cannot_park() {
    #[derive(Default)]
    struct Plain;
    #[async_trait]
    impl NodeExecutor for Plain {
        async fn execute(&self, _: &str, _: &NodeConfig) -> StepResult {
            StepResult::succeeded("ok")
        }
    }

    let report = run(&delayed_graph(5), json!({}), &Plain).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(report.steps.len(), 4);
}

#[test]
fn waiting_statuses_are_not_finished() {
    assert!(!RunStatus::Waiting.is_finished());
    assert!(RunStatus::Succeeded.is_finished());
}
