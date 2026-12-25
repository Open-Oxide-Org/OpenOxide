//! Stress and edge cases for the runner, graph checks and templates.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::json;
use workflow::{
    ConditionOperator, Context, Edge, GraphError, HttpMethod, Node, NodeConfig, NodeExecutor, Port, RunReport,
    RunStatus, StepResult, StepStatus, WorkflowGraph, render, run,
};

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<NodeConfig>>,
    cancel_after: Option<usize>,
}

#[async_trait]
impl NodeExecutor for Recorder {
    async fn execute(&self, _node_id: &str, config: &NodeConfig) -> StepResult {
        self.seen.lock().unwrap().push(config.clone());
        if let NodeConfig::RunCommand { command, .. } = config
            && command.contains("fail")
        {
            return StepResult::failed("boom").with_exit_code(Some(1));
        }
        StepResult::succeeded("ok").with_exit_code(Some(0))
    }

    async fn is_cancelled(&self) -> bool {
        self.cancel_after
            .is_some_and(|after| self.seen.lock().unwrap().len() >= after)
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
            server_id: Some(1),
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

fn status_of(report: &RunReport, id: &str) -> StepStatus {
    report.steps.iter().find(|step| step.node_id == id).unwrap().status
}

fn context() -> Context {
    let mut context = Context::new(json!({
        "name": "world",
        "n": 7,
        "ok": true,
        "nothing": null,
        "list": ["a", "b"],
        "deep": { "a": { "b": "found" } },
        "trick": "{{steps.a.output}}",
        "emoji": "héllo ✓",
    }));
    context.record_step("a", "succeeded", "SECRET", Some(0));
    context
}

#[test]
fn renders_every_json_value_shape() {
    let context = context();
    assert_eq!(render("{{trigger.name}}", &context), "world");
    assert_eq!(render("{{trigger.n}}", &context), "7");
    assert_eq!(render("{{trigger.ok}}", &context), "true");
    assert_eq!(render("[{{trigger.nothing}}]", &context), "[]");
    assert_eq!(render("{{trigger.list.1}}", &context), "b");
    assert_eq!(render("{{trigger.list.9}}", &context), "");
    assert_eq!(render("{{trigger.deep.a.b}}", &context), "found");
    assert_eq!(render("{{trigger.deep.a.b.c}}", &context), "");
    assert_eq!(render("{{ trigger.name }}", &context), "world");
    assert_eq!(render("{{trigger.emoji}}!", &context), "héllo ✓!");
    assert_eq!(render("{{steps.a.exit_code}}", &context), "0");
}

#[test]
fn unknown_paths_and_malformed_templates_never_panic() {
    let context = context();
    for template in [
        "{{",
        "}}",
        "{{}}",
        "{{ }}",
        "{{{{",
        "}}{{",
        "{{trigger",
        "{{.}}",
        "{{trigger.}}",
        "{{steps}}",
        "{{steps.}}",
        "{{steps.missing.output}}",
        "{{other.x}}",
        "{{trigger..name}}",
        "a{{b",
        "é{{é}}é",
    ] {
        let _ = render(template, &context);
    }
    assert_eq!(render("{{steps.missing.output}}x", &context), "x");
    assert_eq!(render("keep {{ unterminated", &context), "keep {{ unterminated");
    assert_eq!(render("", &context), "");
}

#[test]
fn a_value_that_looks_like_a_template_is_not_rendered_again() {
    let context = context();
    assert_eq!(render("{{trigger.trick}}", &context), "{{steps.a.output}}");
}

#[test]
fn a_huge_template_renders_quickly() {
    let context = context();
    let template = "{{trigger.name}} ".repeat(50_000);
    let started = Instant::now();
    let rendered = render(&template, &context);
    assert_eq!(rendered.len(), "world ".len() * 50_000);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn self_loops_and_two_node_cycles_are_rejected() {
    let selfloop = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a", "x")],
        edges: vec![edge("t", "a", Port::Next), edge("a", "a", Port::Next)],
    };
    assert!(matches!(selfloop.validate(), Err(GraphError::Cycle(_))));

    let two = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a", "x"), command("b", "y")],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("a", "b", Port::Next),
            edge("b", "a", Port::Error),
        ],
    };
    assert!(matches!(two.validate(), Err(GraphError::Cycle(_))));
}

#[test]
fn ports_a_node_does_not_have_are_rejected() {
    let condition = NodeConfig::Condition {
        left: String::new(),
        operator: ConditionOperator::NonEmpty,
        right: String::new(),
    };
    let graph = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), node("c", condition), command("a", "x")],
        edges: vec![edge("t", "c", Port::Next), edge("c", "a", Port::Next)],
    };
    assert!(matches!(graph.validate(), Err(GraphError::InvalidPort { .. })));

    let graph = WorkflowGraph {
        nodes: vec![node("t", NodeConfig::Trigger), command("a", "x"), command("b", "y")],
        edges: vec![edge("t", "a", Port::Next), edge("a", "b", Port::True)],
    };
    assert!(matches!(graph.validate(), Err(GraphError::InvalidPort { .. })));
}

#[tokio::test]
async fn a_trigger_only_graph_succeeds() {
    let report = run(&WorkflowGraph::starter(), json!({}), &Recorder::default())
        .await
        .unwrap();
    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(report.steps.len(), 1);
}

#[tokio::test]
async fn nodes_nothing_leads_to_are_skipped_without_failing_the_run() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "x"),
            command("orphan", "y"),
        ],
        edges: vec![edge("t", "a", Port::Next)],
    };
    let report = run(&graph, json!({}), &Recorder::default()).await.unwrap();
    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(status_of(&report, "orphan"), StepStatus::Skipped);
}

#[tokio::test]
async fn a_join_after_a_condition_runs_when_either_branch_was_taken() {
    let condition = NodeConfig::Condition {
        left: "{{trigger.go}}".into(),
        operator: ConditionOperator::Equals,
        right: "yes".into(),
    };
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node("c", condition),
            command("yes", "y"),
            command("no", "n"),
            command("join", "j"),
        ],
        edges: vec![
            edge("t", "c", Port::Next),
            edge("c", "yes", Port::True),
            edge("c", "no", Port::False),
            edge("yes", "join", Port::Next),
            edge("no", "join", Port::Next),
        ],
    };
    for (go, taken, skipped) in [("yes", "yes", "no"), ("nope", "no", "yes")] {
        let report = run(&graph, json!({ "go": go }), &Recorder::default()).await.unwrap();
        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(status_of(&report, taken), StepStatus::Succeeded);
        assert_eq!(status_of(&report, skipped), StepStatus::Skipped);
        assert_eq!(status_of(&report, "join"), StepStatus::Succeeded);
    }
}

#[tokio::test]
async fn a_failing_recovery_step_fails_the_run() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "fail"),
            command("recover", "fail again"),
            command("after", "x"),
        ],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("a", "recover", Port::Error),
            edge("recover", "after", Port::Next),
        ],
    };
    let report = run(&graph, json!({}), &Recorder::default()).await.unwrap();
    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(status_of(&report, "recover"), StepStatus::Failed);
    assert_eq!(status_of(&report, "after"), StepStatus::Skipped);
}

#[tokio::test]
async fn a_failure_on_one_branch_stops_the_other_branch_that_has_not_run_yet() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("bad", "fail"),
            command("good", "fine"),
        ],
        edges: vec![edge("t", "bad", Port::Next), edge("t", "good", Port::Next)],
    };
    let report = run(&graph, json!({}), &Recorder::default()).await.unwrap();
    assert_eq!(report.status, RunStatus::Failed);
    assert_eq!(status_of(&report, "good"), StepStatus::Skipped);
}

#[tokio::test]
async fn a_condition_on_a_skipped_step_reads_empty_values() {
    let condition = |operator, right: &str| NodeConfig::Condition {
        left: "{{steps.never.status}}".into(),
        operator,
        right: right.into(),
    };
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node("c", condition(ConditionOperator::Empty, "")),
            command("then", "x"),
        ],
        edges: vec![edge("t", "c", Port::Next), edge("c", "then", Port::True)],
    };
    let report = run(&graph, json!({}), &Recorder::default()).await.unwrap();
    assert_eq!(status_of(&report, "then"), StepStatus::Succeeded);
}

#[tokio::test]
async fn http_and_notify_templates_render_in_headers_body_and_message() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node(
                "h",
                NodeConfig::HttpRequest {
                    method: HttpMethod::Post,
                    url: "https://x.test/{{trigger.name}}".into(),
                    headers: BTreeMap::from([("X-Who".to_string(), "{{trigger.name}}".to_string())]),
                    body: Some("{\"n\":{{trigger.n}}}".into()),
                },
            ),
            node(
                "n",
                NodeConfig::Notify {
                    channel_id: None,
                    title: "T {{trigger.name}}".into(),
                    message: "{{steps.h.output}} / {{steps.h.exit_code}}".into(),
                },
            ),
        ],
        edges: vec![edge("t", "h", Port::Next), edge("h", "n", Port::Next)],
    };
    let executor = Recorder::default();
    run(&graph, context().trigger, &executor).await.unwrap();

    let seen = executor.seen.lock().unwrap();
    let NodeConfig::HttpRequest { url, headers, body, .. } = &seen[0] else {
        panic!("expected the request first");
    };
    assert_eq!(url, "https://x.test/world");
    assert_eq!(headers["X-Who"], "world");
    assert_eq!(body.as_deref(), Some("{\"n\":7}"));
    let NodeConfig::Notify { title, message, .. } = &seen[1] else {
        panic!("expected the notification second");
    };
    assert_eq!(title, "T world");
    assert_eq!(message, "ok / 0");
}

#[tokio::test]
async fn a_long_chain_runs_in_order_and_fast() {
    const LENGTH: usize = 1500;
    let mut nodes = vec![node("t", NodeConfig::Trigger)];
    let mut edges = Vec::new();
    let mut previous = "t".to_string();
    for index in 0..LENGTH {
        let id = format!("n{index}");
        nodes.push(command(&id, &format!("step {index}")));
        edges.push(edge(&previous, &id, Port::Next));
        previous = id;
    }
    let graph = WorkflowGraph { nodes, edges };
    let started = Instant::now();
    let executor = Recorder::default();
    let report = run(&graph, json!({}), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(executor.seen.lock().unwrap().len(), LENGTH);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_wide_fan_out_into_one_join_runs_the_join_once() {
    const WIDTH: usize = 300;
    let mut nodes = vec![node("t", NodeConfig::Trigger), command("join", "join")];
    let mut edges = Vec::new();
    for index in 0..WIDTH {
        let id = format!("b{index}");
        nodes.push(command(&id, "branch"));
        edges.push(edge("t", &id, Port::Next));
        edges.push(edge(&id, "join", Port::Next));
    }
    let graph = WorkflowGraph { nodes, edges };
    let executor = Recorder::default();
    let report = run(&graph, json!({}), &executor).await.unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    let seen = executor.seen.lock().unwrap();
    let joins = seen
        .iter()
        .filter(|config| matches!(config, NodeConfig::RunCommand { command, .. } if command == "join"))
        .count();
    assert_eq!(joins, 1);
    assert_eq!(seen.len(), WIDTH + 1);
}

#[tokio::test]
async fn cancelling_midway_skips_the_rest_and_reports_cancelled() {
    let graph = WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            command("a", "1"),
            command("b", "2"),
            command("c", "3"),
        ],
        edges: vec![
            edge("t", "a", Port::Next),
            edge("a", "b", Port::Next),
            edge("b", "c", Port::Next),
        ],
    };
    let executor = Recorder {
        cancel_after: Some(2),
        ..Recorder::default()
    };
    let report = run(&graph, json!({}), &executor).await.unwrap();
    assert_eq!(report.status, RunStatus::Cancelled);
    assert_eq!(status_of(&report, "b"), StepStatus::Succeeded);
    assert_eq!(status_of(&report, "c"), StepStatus::Skipped);
}

#[tokio::test(start_paused = true)]
async fn a_delay_of_zero_and_a_saturating_delay_do_not_hang_or_overflow() {
    use workflow::DelayUnit;
    let graph = |amount| WorkflowGraph {
        nodes: vec![
            node("t", NodeConfig::Trigger),
            node(
                "d",
                NodeConfig::Delay {
                    amount,
                    unit: DelayUnit::Seconds,
                },
            ),
        ],
        edges: vec![edge("t", "d", Port::Next)],
    };
    let report = run(&graph(0), json!({}), &Recorder::default()).await.unwrap();
    assert_eq!(report.status, RunStatus::Succeeded);

    let executor = Recorder {
        cancel_after: Some(0),
        ..Recorder::default()
    };
    let report = run(&graph(u64::MAX), json!({}), &executor).await.unwrap();
    assert_eq!(report.status, RunStatus::Cancelled);
}
