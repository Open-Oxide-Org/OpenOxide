use app::jobs::RunWorkflow;
use app::models::{
    User, Workflow, WorkflowRun, WorkflowRunStatus, WorkflowRunStep, WorkflowStepStatus, WorkflowTriggerKind,
};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use workflow::{WorkflowGraph, WorkflowTrigger};

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Hard Tester",
        email: email,
        password: "password123",
    })
    .await
}

fn node(id: &str, config: Value) -> Value {
    json!({ "id": id, "config": config })
}

fn edge(source: &str, target: &str, port: &str) -> Value {
    json!({ "source": source, "target": target, "port": port })
}

async fn workflow_with(owner: &User, trigger: Value, graph: Value) -> laravel::Result<Workflow> {
    create!(Workflow {
        user_id: owner.id,
        name: "hard-flow",
        trigger: serde_json::from_value::<WorkflowTrigger>(trigger).unwrap(),
        graph: serde_json::from_value::<WorkflowGraph>(graph).unwrap(),
        enabled: true,
    })
    .await
}

fn notify_graph() -> Value {
    json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("tell", json!({ "kind": "notify", "title": "Hi {{trigger.who}}", "message": "done" })),
        ],
        "edges": [edge("trigger", "tell", "next")],
    })
}

#[laravel::test]
async fn a_stranger_can_do_nothing_to_someone_elses_workflow(app: Application) -> laravel::Result<()> {
    let owner = user("owner-hard@example.com").await?;
    let stranger = user("stranger-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_graph()).await?;
    let _queue = queue::fake();
    let run = app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({})).await?;
    let id = workflow.id;

    app.get(format!("/workflows/{id}"))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.get(format!("/workflows/{id}/export"))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.post(format!("/workflows/{id}/run"))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.post(format!("/workflows/{id}/rotate-webhook"))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.patch(format!("/workflows/{id}"))
        .acting_as(&stranger)
        .json(json!({ "name": "pwned" }))
        .await
        .assert_forbidden();
    app.delete(format!("/workflows/{id}"))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.get(format!("/workflow-runs/{}/log", run.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.post(format!("/workflow-runs/{}/cancel", run.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();

    assert_eq!(Workflow::find_or_fail(id).await?.name, "hard-flow");
    Ok(())
}

#[laravel::test]
async fn anonymous_visitors_are_sent_to_login(app: Application) -> laravel::Result<()> {
    let owner = user("anon-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_graph()).await?;

    app.get("/workflows").await.assert_redirect();
    app.get(format!("/workflows/{}", workflow.id)).await.assert_redirect();
    app.post(format!("/workflows/{}/run", workflow.id))
        .await
        .assert_redirect();
    Ok(())
}

#[laravel::test]
async fn saving_rejects_every_broken_graph_and_keeps_the_old_one(app: Application) -> laravel::Result<()> {
    let owner = user("broken-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_graph()).await?;
    let url = format!("/workflows/{}", workflow.id);
    let before = Workflow::find_or_fail(workflow.id).await?.graph.0;

    let bad_graphs = [
        json!({ "nodes": [], "edges": [] }),
        json!({ "nodes": [node("a", json!({ "kind": "notify", "title": "x", "message": "y" }))], "edges": [] }),
        json!({ "nodes": [node("t", json!({ "kind": "trigger" })), node("t", json!({ "kind": "trigger" }))], "edges": [] }),
        json!({ "nodes": [node("t", json!({ "kind": "trigger" })), node("u", json!({ "kind": "trigger" }))], "edges": [] }),
        json!({ "nodes": [node("t", json!({ "kind": "trigger" }))], "edges": [edge("t", "ghost", "next")] }),
        json!({ "nodes": [node("t", json!({ "kind": "trigger" }))], "edges": [edge("ghost", "t", "next")] }),
        json!({ "nodes": [node("t", json!({ "kind": "trigger" }))], "edges": [edge("t", "t", "next")] }),
        json!({ "nodes": [node("t", json!({ "kind": "mystery" }))], "edges": [] }),
        json!({ "nodes": "not a list", "edges": [] }),
        json!("a string"),
        json!(42),
        json!([]),
    ];
    for graph in bad_graphs {
        app.patch(&url)
            .acting_as(&owner)
            .json(json!({ "graph": graph }))
            .await
            .assert_invalid(&["graph"]);
    }

    assert_eq!(Workflow::find_or_fail(workflow.id).await?.graph.0, before);
    Ok(())
}

#[laravel::test]
async fn blank_text_fields_save_and_round_trip(app: Application) -> laravel::Result<()> {
    let owner = user("blank-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), json!(WorkflowGraph::starter())).await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("cmd", json!({ "kind": "run_command", "command": "", "server_id": null, "timeout_secs": 30 })),
            node("http", json!({ "kind": "http_request", "method": "get", "url": "", "headers": {}, "body": "" })),
            node("cond", json!({ "kind": "condition", "left": "", "operator": "non_empty", "right": null })),
            node("note", json!({ "kind": "notify", "title": null, "message": "" })),
        ],
        "edges": [
            edge("trigger", "cmd", "next"),
            edge("cmd", "http", "next"),
            edge("http", "cond", "next"),
            edge("cond", "note", "true"),
        ],
    });

    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "graph": graph }))
        .await
        .assert_redirect();
    assert_eq!(Workflow::find_or_fail(workflow.id).await?.graph.0.nodes.len(), 5);
    Ok(())
}

#[laravel::test]
async fn every_condition_operator_name_the_editor_sends_is_accepted(app: Application) -> laravel::Result<()> {
    let owner = user("ops-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), json!(WorkflowGraph::starter())).await?;

    for operator in [
        "equals",
        "not_equals",
        "contains",
        "non_empty",
        "exit_code_zero",
        "empty",
        "starts_with",
        "ends_with",
        "greater_than",
        "less_than",
    ] {
        let graph = json!({
            "nodes": [
                node("trigger", json!({ "kind": "trigger" })),
                node("c", json!({ "kind": "condition", "left": "a", "operator": operator, "right": "b" })),
            ],
            "edges": [edge("trigger", "c", "next")],
        });
        app.patch(format!("/workflows/{}", workflow.id))
            .acting_as(&owner)
            .json(json!({ "graph": graph }))
            .await
            .assert_redirect();
    }

    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "graph": {
            "nodes": [
                node("trigger", json!({ "kind": "trigger" })),
                node("c", json!({ "kind": "condition", "left": "a", "operator": "regex", "right": "b" })),
            ],
            "edges": [],
        } }))
        .await
        .assert_invalid(&["graph"]);
    Ok(())
}

#[laravel::test]
async fn the_webhook_survives_hostile_bodies(app: Application) -> laravel::Result<()> {
    let owner = user("hook-hard@example.com").await?;
    let mut workflow = workflow_with(&owner, json!({ "kind": "webhook" }), notify_graph()).await?;
    update!(workflow {
        webhook_hash: Some("hard-hash")
    })
    .await?;
    let _queue = queue::fake();

    let big = "x".repeat(512 * 1024);
    let bodies = [
        Value::Null,
        json!([1, 2, 3]),
        json!("just text"),
        json!({ "who": "{{steps.x.output}}", "deep": { "a": [1, { "b": null }] } }),
        json!({ "who": big }),
    ];
    for body in bodies {
        let mut request = app.post("/webhooks/workflows/hard-hash");
        if !body.is_null() {
            request = request.json(body);
        }
        request.await.assert_status(202);
        let run = WorkflowRun::query()
            .filter(WorkflowRun::workflow_id.eq(workflow.id))
            .order_by(WorkflowRun::id.desc())
            .first()
            .await?
            .unwrap();
        app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    }

    app.get("/webhooks/workflows/hard-hash").await.assert_status(405);
    app.post("/webhooks/workflows/HARD-HASH").await.assert_not_found();
    app.post("/webhooks/workflows/hard-hash%20").await.assert_not_found();

    let runs = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .get()
        .await?;
    assert_eq!(runs.len(), 5);
    Ok(())
}

#[laravel::test]
async fn a_finished_step_keeps_both_its_start_and_end_time(app: Application) -> laravel::Result<()> {
    let owner = user("times-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_graph()).await?;
    let _queue = queue::fake();

    let run =
        app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({ "who": "Ann" })).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    let steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run.id))
        .get()
        .await?;
    assert_eq!(steps.len(), 2);
    for step in steps {
        assert_eq!(step.status, WorkflowStepStatus::Succeeded, "{}", step.node_id);
        assert!(step.started_at.is_some(), "{} lost its start time", step.node_id);
        assert!(step.finished_at.is_some(), "{} has no end time", step.node_id);
    }
    Ok(())
}

#[laravel::test]
async fn a_command_without_a_server_fails_the_step_and_the_run(app: Application) -> laravel::Result<()> {
    let owner = user("noserver-hard@example.com").await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("cmd", json!({ "kind": "run_command", "command": "echo hi", "server_id": null, "timeout_secs": 5 })),
            node("after", json!({ "kind": "notify", "title": "never", "message": "never" })),
        ],
        "edges": [edge("trigger", "cmd", "next"), edge("cmd", "after", "next")],
    });
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), graph).await?;
    let _queue = queue::fake();

    let run = app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({})).await?;
    app.job(RunWorkflow { run_id: run.id }).await;

    let run = WorkflowRun::find_or_fail(run.id).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    let output = run.output().await;
    assert!(output.contains("Choose a server"), "{output}");
    let after = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run.id) & WorkflowRunStep::node_id.eq("after"))
        .first()
        .await?
        .unwrap();
    assert_eq!(after.status, WorkflowStepStatus::Skipped);
    Ok(())
}

#[laravel::test]
async fn only_one_run_of_a_workflow_is_active_at_a_time(app: Application) -> laravel::Result<()> {
    let owner = user("many-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_graph()).await?;
    let queue = queue::fake();
    let url = format!("/workflows/{}/run", workflow.id);

    app.post(&url).acting_as(&owner).await.assert_redirect();
    for _ in 0..10 {
        app.post(&url).acting_as(&owner).await.assert_status(409);
    }
    queue.assert_pushed_times::<RunWorkflow>(1);

    let run = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .first()
        .await?
        .unwrap();
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    app.post(&url).acting_as(&owner).await.assert_redirect();
    queue.assert_pushed_times::<RunWorkflow>(2);
    Ok(())
}

#[laravel::test]
async fn simultaneous_run_requests_queue_exactly_one_run(app: Application) -> laravel::Result<()> {
    let owner = user("race-hard@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_graph()).await?;
    let _queue = queue::fake();

    let results = futures_util::future::join_all((0..12).map(|_| {
        app.post(format!("/workflows/{}/run", workflow.id))
            .acting_as(&owner)
            .into_future()
    }))
    .await;
    drop(results);

    let runs = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .get()
        .await?;
    assert_eq!(runs.len(), 1, "12 simultaneous clicks created {} runs", runs.len());
    Ok(())
}
