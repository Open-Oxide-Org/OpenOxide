use app::console::{queue_due_workflows, resume_waiting_workflows};
use app::events::{BackupFailed, DeploymentFinished, GitPushed, ServiceDown};
use app::jobs::RunWorkflow;
use app::models::{
    InAppNotification, Project, Service, User, Workflow, WorkflowRun, WorkflowRunStatus, WorkflowRunStep,
    WorkflowStepStatus, WorkflowTriggerKind, Workspace,
};
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::{broadcast, queue};
use serde_json::{Value, json};
use workflow::{WorkflowGraph, WorkflowTrigger};

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Workflow User",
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
        name: "deploy-flow",
        trigger: serde_json::from_value::<WorkflowTrigger>(trigger).unwrap(),
        graph: serde_json::from_value::<WorkflowGraph>(graph).unwrap(),
        enabled: true,
    })
    .await
}

fn notify_chain() -> Value {
    json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("check", json!({
                "kind": "condition",
                "left": "{{trigger.env}}",
                "operator": "equals",
                "right": "prod",
            })),
            node("yes", json!({ "kind": "notify", "title": "Deploying {{trigger.env}}", "message": "go" })),
            node("no", json!({ "kind": "notify", "title": "Skipped", "message": "no" })),
        ],
        "edges": [
            edge("trigger", "check", "next"),
            edge("check", "yes", "true"),
            edge("check", "no", "false"),
        ],
    })
}

#[laravel::test]
async fn a_user_can_create_edit_and_delete_a_workflow(app: Application) -> laravel::Result<()> {
    let owner = user("flow@example.com").await?;
    let stranger = user("stranger@example.com").await?;

    app.get("/workflows").acting_as(&owner).await.assert_ok();
    app.post("/workflows")
        .acting_as(&owner)
        .json(json!({ "name": "nightly", "description": "Prunes things" }))
        .await
        .assert_redirect();

    let workflow = Workflow::query()
        .filter(Workflow::user_id.eq(owner.id))
        .first()
        .await?
        .expect("workflow should be created");
    assert_eq!(workflow.trigger.0, WorkflowTrigger::Manual);
    assert_eq!(workflow.graph.0, WorkflowGraph::starter());

    app.get(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .await
        .assert_ok();
    app.get(format!("/workflows/{}", workflow.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();

    app.post("/workflows")
        .acting_as(&owner)
        .json(json!({ "name": "nightly" }))
        .await
        .assert_invalid(&["name"]);

    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({
            "trigger": { "kind": "schedule", "cron": "*/5 * * * *", "timezone": "Europe/Berlin" },
            "graph": notify_chain(),
        }))
        .await
        .assert_redirect();
    let saved = Workflow::find_or_fail(workflow.id).await?;
    assert_eq!(saved.graph.0.nodes.len(), 4);
    assert!(saved.next_run_at.is_some());
    assert!(saved.webhook_hash.is_none());

    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "trigger": { "kind": "webhook" } }))
        .await
        .assert_redirect();
    let hooked = Workflow::find_or_fail(workflow.id).await?;
    let hash = hooked.webhook_hash.clone().expect("a webhook workflow gets a hash");
    assert!(hooked.next_run_at.is_none());

    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "description": "Still a webhook" }))
        .await
        .assert_redirect();
    assert_eq!(Workflow::find_or_fail(workflow.id).await?.webhook_hash, Some(hash));

    app.delete(format!("/workflows/{}", workflow.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.delete(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/workflows");
    assert!(Workflow::find(workflow.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn saving_refuses_graphs_and_triggers_that_could_not_run(app: Application) -> laravel::Result<()> {
    let owner = user("invalid@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), json!(WorkflowGraph::starter())).await?;
    let url = format!("/workflows/{}", workflow.id);

    let cycle = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("a", json!({ "kind": "delay", "amount": 1, "unit": "seconds" })),
            node("b", json!({ "kind": "delay", "amount": 1, "unit": "seconds" })),
        ],
        "edges": [edge("trigger", "a", "next"), edge("a", "b", "next"), edge("b", "a", "next")],
    });
    app.patch(&url)
        .acting_as(&owner)
        .json(json!({ "graph": cycle }))
        .await
        .assert_invalid(&["graph"]);
    app.patch(&url)
        .acting_as(&owner)
        .json(json!({ "trigger": { "kind": "schedule", "cron": "not a cron", "timezone": null } }))
        .await
        .assert_invalid(&["trigger"]);
    app.patch(&url)
        .acting_as(&owner)
        .json(json!({ "trigger": { "kind": "teleport" } }))
        .await
        .assert_invalid(&["trigger"]);

    assert_eq!(
        Workflow::find_or_fail(workflow.id).await?.graph.0,
        WorkflowGraph::starter()
    );

    Ok(())
}

#[laravel::test]
async fn running_queues_one_job_and_a_run_can_be_cancelled(app: Application) -> laravel::Result<()> {
    let owner = user("runner@example.com").await?;
    let stranger = user("nosy@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_chain()).await?;
    let queue = queue::fake();
    let run_url = format!("/workflows/{}/run", workflow.id);

    app.post(&run_url).acting_as(&stranger).await.assert_forbidden();
    app.post(&run_url).acting_as(&owner).await.assert_redirect();
    app.post(&run_url).acting_as(&owner).await.assert_status(409);
    queue.assert_pushed_times::<RunWorkflow>(1);

    let run = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .first()
        .await?
        .expect("a run was queued");
    assert_eq!(run.status, WorkflowRunStatus::Queued);
    assert_eq!(run.trigger_kind, WorkflowTriggerKind::Manual);
    assert_eq!(
        run.log_path.as_deref(),
        Some(format!("workflow-runs/{}.log", run.id).as_str())
    );
    assert_eq!(
        Workflow::find_or_fail(workflow.id).await?.last_status,
        Some(WorkflowRunStatus::Queued)
    );

    let cancel_url = format!("/workflow-runs/{}/cancel", run.id);
    app.post(&cancel_url).acting_as(&stranger).await.assert_forbidden();
    app.post(&cancel_url).acting_as(&owner).await.assert_redirect();
    app.post(&cancel_url).acting_as(&owner).await.assert_status(409);
    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Cancelled
    );

    // A worker picking up the cancelled run leaves it alone.
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Cancelled
    );

    Ok(())
}

#[laravel::test]
async fn a_run_walks_the_matching_branch_and_logs_to_a_file(app: Application) -> laravel::Result<()> {
    let owner = user("branch@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_chain()).await?;
    let _queue = queue::fake();
    let broadcasts = broadcast::fake();

    let run =
        app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({ "env": "prod" })).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    let run = WorkflowRun::find_or_fail(run.id).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    assert!(run.started_at.is_some() && run.finished_at.is_some());

    let steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run.id))
        .get()
        .await?;
    let status = |id: &str| steps.iter().find(|step| step.node_id == id).unwrap().status;
    assert_eq!(status("trigger"), WorkflowStepStatus::Succeeded);
    assert_eq!(status("yes"), WorkflowStepStatus::Succeeded);
    assert_eq!(status("no"), WorkflowStepStatus::Skipped);

    let log = run.output().await;
    assert!(log.contains("▶ check"), "{log}");
    assert!(log.contains("✔ yes"), "{log}");
    assert!(log.contains("no skipped"), "{log}");

    let inbox = InAppNotification::query()
        .filter(InAppNotification::user_id.eq(owner.id))
        .get()
        .await?;
    assert!(inbox.iter().any(|note| note.title == "Deploying prod"));
    assert!(!inbox.iter().any(|note| note.title == "Skipped"));

    let saved = Workflow::find_or_fail(workflow.id).await?;
    assert_eq!(saved.last_status, Some(WorkflowRunStatus::Succeeded));
    assert!(saved.last_run_at.is_some());
    broadcasts.assert_broadcasted_where::<app::events::WorkflowRunChanged>(|event| {
        event.channels == [format!("private-user.{}", owner.id)]
            && event.payload["run_id"] == run.id
            && event.payload["status"] == "succeeded"
    });

    Ok(())
}

#[laravel::test]
async fn a_failed_request_follows_the_error_edge(app: Application) -> laravel::Result<()> {
    let owner = user("errors@example.com").await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("ping", json!({ "kind": "http_request", "method": "post", "url": "https://hooks.test/{{trigger.name}}", "body": "{}" })),
            node("alert", json!({ "kind": "notify", "title": "Ping failed", "message": "{{steps.ping.output}}" })),
        ],
        "edges": [edge("trigger", "ping", "next"), edge("ping", "alert", "error")],
    });
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), graph).await?;
    let _queue = queue::fake();
    let http = client::fake().with("*", client::response().status(503).body("down"));

    let run =
        app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({ "name": "health" })).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    http.assert_sent(|request| request.url().ends_with("/health"));
    let run = WorkflowRun::find_or_fail(run.id).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    let steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run.id))
        .get()
        .await?;
    assert_eq!(
        steps.iter().find(|step| step.node_id == "ping").unwrap().status,
        WorkflowStepStatus::Failed
    );
    let inbox = InAppNotification::query()
        .filter(InAppNotification::user_id.eq(owner.id))
        .get()
        .await?;
    assert!(
        inbox
            .iter()
            .any(|note| note.title == "Ping failed" && note.body.contains("HTTP 503"))
    );

    Ok(())
}

#[laravel::test]
async fn an_unhandled_failure_fails_the_run_and_alerts_the_owner(app: Application) -> laravel::Result<()> {
    let owner = user("fails@example.com").await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("ping", json!({ "kind": "http_request", "url": "https://hooks.test/x" })),
            node("after", json!({ "kind": "notify", "title": "Never", "message": "no" })),
        ],
        "edges": [edge("trigger", "ping", "next"), edge("ping", "after", "next")],
    });
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), graph).await?;
    let _queue = queue::fake();
    let _http = client::fake().with("*", client::response().status(500));

    let run = app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({})).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Failed
    );
    assert_eq!(
        Workflow::find_or_fail(workflow.id).await?.last_status,
        Some(WorkflowRunStatus::Failed)
    );
    let inbox = InAppNotification::query()
        .filter(InAppNotification::user_id.eq(owner.id))
        .get()
        .await?;
    assert!(inbox.iter().any(|note| note.title == "Workflow deploy-flow failed"));
    assert!(!inbox.iter().any(|note| note.title == "Never"));

    Ok(())
}

#[laravel::test]
async fn the_webhook_url_starts_a_run_only_for_an_enabled_webhook_workflow(app: Application) -> laravel::Result<()> {
    let owner = user("hook@example.com").await?;
    let mut workflow = workflow_with(&owner, json!({ "kind": "webhook" }), notify_chain()).await?;
    update!(workflow {
        webhook_hash: Some("secret-hash")
    })
    .await?;
    let queue = queue::fake();

    app.post("/webhooks/workflows/wrong-hash").await.assert_not_found();
    app.post("/webhooks/workflows/secret-hash")
        .json(json!({ "env": "prod" }))
        .await
        .assert_status(202);
    queue.assert_pushed_times::<RunWorkflow>(1);
    let run = WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .first()
        .await?
        .unwrap();
    assert_eq!(run.trigger_kind, WorkflowTriggerKind::Webhook);
    assert!(run.trigger_payload.unwrap().contains("prod"));

    update!(workflow { enabled: false }).await?;
    app.post("/webhooks/workflows/secret-hash").await.assert_not_found();

    update!(workflow {
        enabled: true,
        trigger: WorkflowTrigger::Manual
    })
    .await?;
    app.post("/webhooks/workflows/secret-hash").await.assert_not_found();

    Ok(())
}

#[laravel::test]
async fn the_scheduler_queues_due_schedule_workflows_only(_app: Application) -> laravel::Result<()> {
    let owner = user("cron@example.com").await?;
    let every_minute = workflow_with(
        &owner,
        json!({ "kind": "schedule", "cron": "* * * * *", "timezone": null }),
        notify_chain(),
    )
    .await?;
    let manual = create!(Workflow {
        user_id: owner.id,
        name: "manual-flow",
        trigger: WorkflowTrigger::Manual,
        graph: serde_json::from_value::<WorkflowGraph>(notify_chain()).unwrap(),
        enabled: true,
    })
    .await?;
    let paused = create!(Workflow {
        user_id: owner.id,
        name: "paused-flow",
        trigger: (WorkflowTrigger::Schedule {
            cron: "* * * * *".into(),
            timezone: None,
        }),
        graph: serde_json::from_value::<WorkflowGraph>(notify_chain()).unwrap(),
        enabled: false,
    })
    .await?;
    let queue = queue::fake();

    queue_due_workflows().await?;
    queue_due_workflows().await?;

    queue.assert_pushed_times::<RunWorkflow>(1);
    let runs = WorkflowRun::query().get().await?;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].workflow_id, every_minute.id);
    assert_eq!(runs[0].trigger_kind, WorkflowTriggerKind::Schedule);
    assert!(
        WorkflowRun::query()
            .filter(WorkflowRun::workflow_id.eq(manual.id))
            .first()
            .await?
            .is_none()
    );
    assert!(
        WorkflowRun::query()
            .filter(WorkflowRun::workflow_id.eq(paused.id))
            .first()
            .await?
            .is_none()
    );

    Ok(())
}

#[laravel::test]
async fn a_runs_log_is_served_to_its_owner_and_deleted_with_the_workflow(app: Application) -> laravel::Result<()> {
    let owner = user("logs@example.com").await?;
    let stranger = user("peeker@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_chain()).await?;
    let _queue = queue::fake();

    let run =
        app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({ "env": "prod" })).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    let url = format!("/workflow-runs/{}/log", run.id);

    let body: Value = app.get(&url).acting_as(&owner).await.assert_ok().json();
    assert!(body["output"].as_str().unwrap().contains("✔ yes"));
    app.get(&url).acting_as(&stranger).await.assert_forbidden();

    let path = run.log_path.clone().unwrap();
    assert!(app::services::log_files::resolve(&path).unwrap().exists());
    app.delete(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .await;
    assert!(!app::services::log_files::resolve(&path).unwrap().exists());

    Ok(())
}

fn notify_graph() -> Value {
    json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("tell", json!({ "kind": "notify", "title": "Fired {{trigger.event}}", "message": "service {{trigger.service_id}}" })),
        ],
        "edges": [edge("trigger", "tell", "next")],
    })
}

async fn named_workflow(owner: &User, name: &str, trigger: Value, graph: Value) -> laravel::Result<Workflow> {
    scoped_workflow(owner, None, name, trigger, graph, true).await
}

async fn scoped_workflow(
    owner: &User,
    workspace_id: Option<u64>,
    name: &str,
    trigger: Value,
    graph: Value,
    enabled: bool,
) -> laravel::Result<Workflow> {
    create!(Workflow {
        user_id: owner.id,
        workspace_id: workspace_id,
        name: name,
        trigger: serde_json::from_value::<WorkflowTrigger>(trigger).unwrap(),
        graph: serde_json::from_value::<WorkflowGraph>(graph).unwrap(),
        enabled: enabled,
    })
    .await
}

async fn service_in(owner: &User, workspace_id: Option<u64>, slug: &str) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: owner.id,
        workspace_id: workspace_id,
        name: slug,
        slug: slug,
        description: None::<String>,
    })
    .await?;
    create!(Service {
        project_id: project.id,
        name: "web",
    })
    .await
}

async fn runs_of(workflow: &Workflow) -> laravel::Result<Vec<WorkflowRun>> {
    WorkflowRun::query()
        .filter(WorkflowRun::workflow_id.eq(workflow.id))
        .order_by(WorkflowRun::id.asc())
        .get()
        .await
}

#[laravel::test]
async fn event_triggers_start_only_matching_enabled_workflows_of_the_workspace(
    _app: Application,
) -> laravel::Result<()> {
    let owner = user("events@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let other_team = Workspace::open(&owner, "Other", false).await?;
    let service = service_in(&owner, Some(team.id), "events-team").await?;
    let elsewhere = service_in(&owner, Some(other_team.id), "events-other").await?;
    let queue = queue::fake();

    let team_id = Some(team.id);
    let any_failure = scoped_workflow(
        &owner,
        team_id,
        "any-failure",
        json!({ "kind": "deploy_finished", "outcome": "failed" }),
        notify_graph(),
        true,
    )
    .await?;
    let this_service = scoped_workflow(
        &owner,
        team_id,
        "this-service",
        json!({ "kind": "deploy_finished", "service_id": service.id }),
        notify_graph(),
        true,
    )
    .await?;
    let other_service = scoped_workflow(
        &owner,
        team_id,
        "other-service",
        json!({ "kind": "deploy_finished", "service_id": elsewhere.id }),
        notify_graph(),
        true,
    )
    .await?;
    let on_main = scoped_workflow(
        &owner,
        team_id,
        "on-main",
        json!({ "kind": "git_push", "branch": "main" }),
        notify_graph(),
        true,
    )
    .await?;
    let down = scoped_workflow(
        &owner,
        team_id,
        "down",
        json!({ "kind": "service_down", "project_id": service.project_id }),
        notify_graph(),
        true,
    )
    .await?;
    let backup = scoped_workflow(
        &owner,
        team_id,
        "backup",
        json!({ "kind": "backup_failed" }),
        notify_graph(),
        true,
    )
    .await?;
    let manual = scoped_workflow(
        &owner,
        team_id,
        "manual",
        json!({ "kind": "manual" }),
        notify_graph(),
        true,
    )
    .await?;
    // The same trigger in another workspace and a disabled one never start.
    let foreign = scoped_workflow(
        &owner,
        Some(other_team.id),
        "foreign",
        json!({ "kind": "deploy_finished" }),
        notify_graph(),
        true,
    )
    .await?;
    let disabled = scoped_workflow(
        &owner,
        team_id,
        "disabled",
        json!({ "kind": "deploy_finished" }),
        notify_graph(),
        false,
    )
    .await?;

    DeploymentFinished {
        user_id: owner.id,
        service_id: service.id,
        service_name: service.name.clone(),
        deployment_id: 41,
        status: "failed".into(),
        summary: "build broke".into(),
    }
    .dispatch()
    .await?;

    assert_eq!(runs_of(&any_failure).await?.len(), 1);
    assert_eq!(runs_of(&this_service).await?.len(), 1);
    for untouched in [&other_service, &on_main, &down, &backup, &manual, &foreign, &disabled] {
        assert!(
            runs_of(untouched).await?.is_empty(),
            "{} should not run",
            untouched.name
        );
    }
    let run = &runs_of(&this_service).await?[0];
    assert_eq!(run.trigger_kind, WorkflowTriggerKind::DeployFinished);
    let payload: Value = serde_json::from_str(run.trigger_payload.as_deref().unwrap()).unwrap();
    assert_eq!(payload["service_id"], service.id);
    assert_eq!(payload["status"], "failed");
    assert_eq!(payload["deployment_id"], 41);
    queue.assert_pushed_times::<RunWorkflow>(2);

    GitPushed {
        service_id: service.id,
        branch: "main".into(),
        commit: Some("abc123".into()),
    }
    .dispatch()
    .await?;
    ServiceDown {
        service_id: service.id,
        reason: "crashed".into(),
    }
    .dispatch()
    .await?;
    BackupFailed {
        service_id: service.id,
        backup_id: 3,
        output: "no space".into(),
    }
    .dispatch()
    .await?;
    for fired in [&on_main, &down, &backup] {
        let runs = runs_of(fired).await?;
        assert_eq!(runs.len(), 1, "{} should run once", fired.name);
        let payload: Value = serde_json::from_str(runs[0].trigger_payload.as_deref().unwrap()).unwrap();
        assert_eq!(payload["service_id"], service.id);
    }
    assert_eq!(runs_of(&on_main).await?[0].trigger_kind, WorkflowTriggerKind::GitPush);
    assert_eq!(runs_of(&down).await?[0].trigger_kind, WorkflowTriggerKind::ServiceDown);
    assert_eq!(
        runs_of(&backup).await?[0].trigger_kind,
        WorkflowTriggerKind::BackupFailed
    );

    Ok(())
}

#[laravel::test]
async fn a_long_delay_parks_the_run_and_the_scheduler_resumes_it(app: Application) -> laravel::Result<()> {
    let owner = user("waiter@example.com").await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("before", json!({ "kind": "notify", "title": "Before", "message": "x" })),
            node("pause", json!({ "kind": "delay", "amount": 2, "unit": "hours" })),
            node("after", json!({ "kind": "notify", "title": "After {{trigger.who}}", "message": "y" })),
        ],
        "edges": [edge("trigger", "before", "next"), edge("before", "pause", "next"), edge("pause", "after", "next")],
    });
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), graph).await?;
    let queue = queue::fake();
    let run =
        app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({ "who": "me" })).await?;

    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    let mut parked = WorkflowRun::find_or_fail(run.id).await?;
    assert_eq!(parked.status, WorkflowRunStatus::Waiting);
    let wake_at = parked.wake_at.expect("a parked run knows when to wake");
    assert!(wake_at.as_second() > laravel::now().timestamp().as_second() + 3600);
    assert!(parked.checkpoint.is_some());
    assert_eq!(
        Workflow::find_or_fail(workflow.id).await?.last_status,
        Some(WorkflowRunStatus::Waiting)
    );
    let steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run.id))
        .get()
        .await?;
    let status_of = |id: &str| steps.iter().find(|step| step.node_id == id).unwrap().status;
    assert_eq!(status_of("pause"), WorkflowStepStatus::Waiting);
    assert_eq!(status_of("after"), WorkflowStepStatus::Pending);
    // A waiting run still counts as the workflow's run in progress.
    assert!(
        app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({}))
            .await
            .is_err()
    );

    // Not due yet: the tick leaves it alone.
    resume_waiting_workflows().await?;
    queue.assert_pushed_times::<RunWorkflow>(1);
    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Waiting
    );

    // Due: the stored wake time, not any worker's memory, brings it back. Two ticks wake it once.
    update!(parked {
        wake_at: Some(laravel::now() - 1.minutes())
    })
    .await?;
    resume_waiting_workflows().await?;
    resume_waiting_workflows().await?;
    queue.assert_pushed_times::<RunWorkflow>(2);
    let woken = WorkflowRun::find_or_fail(run.id).await?;
    assert_eq!(woken.status, WorkflowRunStatus::Queued);
    assert!(woken.wake_at.is_none());

    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    let done = WorkflowRun::find_or_fail(run.id).await?;
    assert_eq!(done.status, WorkflowRunStatus::Succeeded);
    let steps = WorkflowRunStep::query()
        .filter(WorkflowRunStep::workflow_run_id.eq(run.id))
        .get()
        .await?;
    assert!(steps.iter().all(|step| step.status == WorkflowStepStatus::Succeeded));
    let titles: Vec<String> = InAppNotification::query()
        .get()
        .await?
        .into_iter()
        .map(|n| n.title)
        .collect();
    assert!(titles.contains(&"Before".to_string()));
    assert!(
        titles.contains(&"After me".to_string()),
        "the trigger payload survives the pause: {titles:?}"
    );
    assert_eq!(
        titles.iter().filter(|title| title.as_str() == "Before").count(),
        1,
        "steps before the pause do not run twice"
    );

    Ok(())
}

#[laravel::test]
async fn a_waiting_run_can_be_cancelled(app: Application) -> laravel::Result<()> {
    let owner = user("cancel-wait@example.com").await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("pause", json!({ "kind": "delay", "amount": 1, "unit": "hours" })),
        ],
        "edges": [edge("trigger", "pause", "next")],
    });
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), graph).await?;
    let _queue = queue::fake();
    let run = app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({})).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();

    app.post(format!("/workflow-runs/{}/cancel", run.id))
        .acting_as(&owner)
        .await
        .assert_redirect();

    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Cancelled
    );
    update!(WorkflowRun::query().filter(WorkflowRun::id.eq(run.id)) { wake_at: Some(laravel::now() - 1.minutes()) })
        .await?;
    assert_eq!(app::actions::workflows::wake_due_runs().await?, 0);

    Ok(())
}

fn calls(workflow_id: u64) -> Value {
    json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("sub", json!({ "kind": "run_workflow", "workflow_id": workflow_id })),
        ],
        "edges": [edge("trigger", "sub", "next")],
    })
}

async fn run_to_the_end(app: &Application, workflow: &Workflow) -> laravel::Result<WorkflowRun> {
    let run = app::actions::workflows::queue_run(workflow, WorkflowTriggerKind::Manual, json!({})).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    WorkflowRun::find_or_fail(run.id).await
}

#[laravel::test]
async fn a_sub_workflow_runs_inside_its_parent_step(app: Application) -> laravel::Result<()> {
    let owner = user("sub@example.com").await?;
    let child = named_workflow(&owner, "child", json!({ "kind": "manual" }), notify_graph()).await?;
    let parent = named_workflow(&owner, "parent", json!({ "kind": "manual" }), calls(child.id)).await?;
    let _queue = queue::fake();

    let run = run_to_the_end(&app, &parent).await?;

    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    let child_runs = runs_of(&child).await?;
    assert_eq!(child_runs.len(), 1);
    assert_eq!(child_runs[0].status, WorkflowRunStatus::Succeeded);
    assert_eq!(child_runs[0].parent_run_id, Some(run.id));
    assert_eq!(child_runs[0].depth, 1);
    assert_eq!(child_runs[0].trigger_kind, WorkflowTriggerKind::SubWorkflow);
    assert!(run.output().await.contains("child succeeded"));

    Ok(())
}

#[laravel::test]
async fn sub_workflows_cannot_recurse(app: Application) -> laravel::Result<()> {
    let owner = user("cycle@example.com").await?;
    let _queue = queue::fake();

    let mut alone = named_workflow(&owner, "alone", json!({ "kind": "manual" }), notify_graph()).await?;
    update!(alone {
        graph: serde_json::from_value::<WorkflowGraph>(calls(alone.id)).unwrap()
    })
    .await?;
    let run = run_to_the_end(&app, &alone).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert!(
        run.output().await.contains("would run itself again"),
        "{}",
        run.output().await
    );
    assert_eq!(runs_of(&alone).await?.len(), 1, "no sub-run is started for a cycle");

    // A calls B, and B calls A back.
    let mut a = named_workflow(&owner, "a", json!({ "kind": "manual" }), notify_graph()).await?;
    let b = named_workflow(&owner, "b", json!({ "kind": "manual" }), calls(a.id)).await?;
    update!(a {
        graph: serde_json::from_value::<WorkflowGraph>(calls(b.id)).unwrap()
    })
    .await?;
    let run = run_to_the_end(&app, &a).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert_eq!(runs_of(&b).await?.len(), 1);
    assert!(runs_of(&b).await?[0].status == WorkflowRunStatus::Failed);

    Ok(())
}

#[laravel::test]
async fn sub_workflow_chains_stop_at_the_depth_limit(app: Application) -> laravel::Result<()> {
    let owner = user("deep@example.com").await?;
    let _queue = queue::fake();
    let mut chain = vec![named_workflow(&owner, "leaf", json!({ "kind": "manual" }), notify_graph()).await?];
    for level in 0..workflow::MAX_SUBWORKFLOW_DEPTH + 1 {
        let below = chain.last().unwrap().id;
        chain.push(
            named_workflow(
                &owner,
                &format!("level-{level}"),
                json!({ "kind": "manual" }),
                calls(below),
            )
            .await?,
        );
    }
    let top = chain.last().unwrap();

    let run = run_to_the_end(&app, top).await?;

    assert_eq!(run.status, WorkflowRunStatus::Failed);
    let total: usize = WorkflowRun::query().get().await?.len();
    assert_eq!(
        total,
        workflow::MAX_SUBWORKFLOW_DEPTH,
        "a chain holds at most that many workflows"
    );
    let log = WorkflowRun::query()
        .get()
        .await?
        .into_iter()
        .find(|run| run.depth as usize == workflow::MAX_SUBWORKFLOW_DEPTH - 1)
        .unwrap()
        .output()
        .await;
    assert!(log.contains("nested at most"), "{log}");
    assert!(runs_of(&chain[0]).await?.is_empty(), "the leaf is never reached");

    Ok(())
}

#[laravel::test]
async fn resource_nodes_fail_cleanly_when_the_resource_is_not_the_workspaces(app: Application) -> laravel::Result<()> {
    let owner = user("resource@example.com").await?;
    let stranger = user("resource-stranger@example.com").await?;
    let foreign = service_in(&stranger, None, "resource-foreign").await?;
    let _queue = queue::fake();
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("renew", json!({ "kind": "resource_action", "target": { "resource": "certificate", "id": 987654, "action": "renew" } })),
            node("sync", json!({ "kind": "resource_action", "target": { "resource": "dns_zone", "id": 987654, "action": "sync_records" } })),
            node("rollback", json!({ "kind": "resource_action", "target": { "resource": "service", "id": foreign.id, "action": "rollback" } })),
            node("panel", json!({ "kind": "resource_action", "target": { "resource": "panel_backup", "action": "run" } })),
        ],
        "edges": [
            edge("trigger", "renew", "next"),
            edge("renew", "sync", "error"),
            edge("sync", "rollback", "error"),
            edge("rollback", "panel", "error"),
        ],
    });
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), graph).await?;

    let run = run_to_the_end(&app, &workflow).await?;

    let log = run.output().await;
    assert!(log.contains("✘ renew"), "{log}");
    assert!(log.contains("✘ sync"), "{log}");
    assert!(log.contains("✘ rollback"), "{log}");
    assert!(log.contains("The certificate was not found"), "{log}");
    assert!(log.contains("The DNS zone was not found"), "{log}");
    assert!(log.contains("not found in this workspace"), "{log}");
    assert!(log.contains("✘ panel"), "{log}");

    Ok(())
}

#[laravel::test]
async fn infrastructure_nodes_are_saved_and_fail_cleanly_for_services_outside_the_workspace(
    app: Application,
) -> laravel::Result<()> {
    let owner = user("infra@example.com").await?;
    let stranger = user("infra-stranger@example.com").await?;
    let foreign = service_in(&stranger, None, "infra-foreign").await?;
    let _queue = queue::fake();
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("restart", json!({ "kind": "service_control", "service_id": foreign.id, "action": "restart" })),
            node("backup", json!({ "kind": "backup_service", "service_id": foreign.id })),
            node("scale", json!({ "kind": "swarm_scale", "service_id": foreign.id, "replicas": 3 })),
            node("alert", json!({ "kind": "notify", "title": "Refused", "message": "{{steps.scale.output}}" })),
        ],
        "edges": [
            edge("trigger", "restart", "next"),
            edge("restart", "backup", "error"),
            edge("backup", "scale", "error"),
            edge("scale", "alert", "error"),
        ],
    });
    let workflow = workflow_with(
        &owner,
        json!({ "kind": "manual" }),
        json!({ "nodes": [node("trigger", json!({ "kind": "trigger" }))], "edges": [] }),
    )
    .await?;

    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "graph": graph }))
        .await
        .assert_redirect();
    let saved = Workflow::find_or_fail(workflow.id).await?;
    assert_eq!(saved.graph.0.nodes.len(), 5);
    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "graph": { "nodes": [node("trigger", json!({ "kind": "trigger" })), node("bad", json!({ "kind": "service_control", "service_id": 1, "action": "explode" }))], "edges": [] } }))
        .await
        .assert_invalid(&["graph"]);
    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "trigger": { "kind": "deploy_finished", "outcome": "sideways" } }))
        .await
        .assert_invalid(&["trigger"]);
    app.patch(format!("/workflows/{}", workflow.id))
        .acting_as(&owner)
        .json(json!({ "trigger": { "kind": "server_offline", "server_id": 4 } }))
        .await
        .assert_invalid(&["trigger"]);

    let run = run_to_the_end(&app, &saved).await?;

    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{}", run.output().await);
    let log = run.output().await;
    assert!(log.contains("✘ restart"), "{log}");
    assert!(log.contains("✘ backup"), "{log}");
    assert!(log.contains("✘ scale"), "{log}");
    assert!(log.contains("not found in this workspace"), "{log}");
    assert!(log.contains("✔ alert"), "{log}");

    Ok(())
}

#[laravel::test]
async fn run_changes_are_broadcast_with_the_step_that_changed(app: Application) -> laravel::Result<()> {
    let owner = user("live@example.com").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), notify_chain()).await?;
    let _queue = queue::fake();
    let events = broadcast::fake();

    run_to_the_end(&app, &workflow).await?;

    events.assert_broadcasted_where::<app::events::WorkflowRunChanged>(|event| {
        event.payload["step_id"] == "no"
            && event.payload["step_status"] == "running"
            && event.payload["run_status"] == "running"
    });
    events.assert_broadcasted_where::<app::events::WorkflowRunChanged>(|event| {
        event.payload["step_id"] == "no" && event.payload["step_status"] == "succeeded"
    });
    events.assert_broadcasted_where::<app::events::WorkflowRunChanged>(|event| {
        event.payload["step_id"].is_null() && event.payload["run_status"] == "succeeded"
    });

    Ok(())
}

async fn workflows_of(owner: &User) -> laravel::Result<Vec<Workflow>> {
    Workflow::query()
        .filter(Workflow::user_id.eq(owner.id))
        .order_by(Workflow::id.asc())
        .get()
        .await
}

#[laravel::test]
async fn a_template_seeds_a_valid_workflow_and_checks_the_service(app: Application) -> laravel::Result<()> {
    let owner = user("template@example.com").await?;
    let stranger = user("template-stranger@example.com").await?;
    let mine = service_in(&owner, None, "mine").await?;
    let theirs = service_in(&stranger, None, "theirs").await?;

    app.get("/workflows").acting_as(&owner).await.assert_ok();
    app.post("/workflow-templates")
        .acting_as(&owner)
        .json(json!({ "template": "deploy_failure_alert" }))
        .await
        .assert_redirect();
    app.post("/workflow-templates")
        .acting_as(&owner)
        .json(json!({ "template": "deploy_failure_alert" }))
        .await
        .assert_redirect();
    let created = workflows_of(&owner).await?;
    assert_eq!(created.len(), 2);
    assert_eq!(created[1].name, "Deploy failure alert (2)");
    assert!(matches!(created[0].trigger.0, WorkflowTrigger::DeployFinished { .. }));
    created[0].graph.validate().unwrap();

    app.post("/workflow-templates")
        .acting_as(&owner)
        .json(json!({ "template": "webhook_rolling_restart" }))
        .await
        .assert_invalid(&["service_id"]);
    app.post("/workflow-templates")
        .acting_as(&owner)
        .json(json!({ "template": "webhook_rolling_restart", "service_id": theirs.id }))
        .await
        .assert_invalid(&["export"]);
    app.post("/workflow-templates")
        .acting_as(&owner)
        .json(json!({ "template": "nope" }))
        .await
        .assert_invalid(&["template"]);
    assert_eq!(workflows_of(&owner).await?.len(), 2);

    app.post("/workflow-templates")
        .acting_as(&owner)
        .json(json!({ "template": "webhook_rolling_restart", "service_id": mine.id }))
        .await
        .assert_redirect();
    let restart = workflows_of(&owner).await?.pop().unwrap();
    assert_eq!(restart.trigger.0, WorkflowTrigger::Webhook);
    assert!(restart.webhook_hash.is_some());
    assert!(restart.graph.resources().services.contains(&mine.id));

    Ok(())
}

#[laravel::test]
async fn rotating_the_webhook_retires_the_old_url(app: Application) -> laravel::Result<()> {
    let owner = user("rotate@example.com").await?;
    let stranger = user("rotate-stranger@example.com").await?;
    let manual = workflow_with(&owner, json!({ "kind": "manual" }), notify_chain()).await?;
    let mut hook = workflow_with(&owner, json!({ "kind": "webhook" }), notify_chain()).await?;
    update!(hook {
        webhook_hash: Some("old-hash")
    })
    .await?;
    let _queue = queue::fake();

    app.post(format!("/workflows/{}/rotate-webhook", hook.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.post(format!("/workflows/{}/rotate-webhook", manual.id))
        .acting_as(&owner)
        .await
        .assert_invalid(&["trigger"]);
    app.post(format!("/workflows/{}/rotate-webhook", hook.id))
        .acting_as(&owner)
        .await
        .assert_redirect();

    let fresh = Workflow::find_or_fail(hook.id).await?.webhook_hash.unwrap();
    assert_ne!(fresh, "old-hash");
    assert_eq!(fresh.len(), 40);
    app.post("/webhooks/workflows/old-hash").await.assert_not_found();
    app.post(format!("/webhooks/workflows/{fresh}"))
        .await
        .assert_status(202);

    Ok(())
}

#[laravel::test]
async fn an_export_imports_back_into_the_workspace_without_its_secret(app: Application) -> laravel::Result<()> {
    let owner = user("export@example.com").await?;
    let stranger = user("export-stranger@example.com").await?;
    let service = service_in(&owner, None, "exported").await?;
    let foreign = service_in(&stranger, None, "foreign").await?;
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("save", json!({ "kind": "backup_service", "service_id": service.id })),
        ],
        "edges": [edge("trigger", "save", "next")],
    });
    let mut source = workflow_with(&owner, json!({ "kind": "webhook" }), graph).await?;
    update!(source {
        webhook_hash: Some("exported-secret")
    })
    .await?;

    app.get(format!("/workflows/{}/export", source.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    let export: Value = app
        .get(format!("/workflows/{}/export", source.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert_eq!(export["schema_version"], 1);
    assert_eq!(export["name"], "deploy-flow");
    assert!(!export.to_string().contains("exported-secret"));

    app.post("/workflows/import")
        .acting_as(&owner)
        .json(json!({ "export": export }))
        .await
        .assert_redirect();
    let imported = workflows_of(&owner).await?.pop().unwrap();
    assert_ne!(imported.id, source.id);
    assert_eq!(imported.name, "deploy-flow (2)");
    assert_eq!(imported.graph.0, source.graph.0);
    assert_eq!(imported.trigger.0, WorkflowTrigger::Webhook);
    let hash = imported.webhook_hash.unwrap();
    assert_ne!(hash, "exported-secret");

    let mut elsewhere = export.clone();
    elsewhere["graph"]["nodes"][1]["config"]["service_id"] = json!(foreign.id);
    app.post("/workflows/import")
        .acting_as(&owner)
        .json(json!({ "export": elsewhere }))
        .await
        .assert_invalid(&["export"]);
    assert_eq!(workflows_of(&owner).await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn an_import_refuses_cycles_unknown_versions_and_bad_schedules(app: Application) -> laravel::Result<()> {
    let owner = user("import-bad@example.com").await?;
    let export = |graph: Value, trigger: Value, version: u32| {
        json!({ "export": {
            "schema_version": version,
            "name": "Imported",
            "trigger": trigger,
            "graph": graph,
        } })
    };
    let cycle = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("a", json!({ "kind": "delay", "amount": 1, "unit": "seconds" })),
            node("b", json!({ "kind": "delay", "amount": 1, "unit": "seconds" })),
        ],
        "edges": [edge("trigger", "a", "next"), edge("a", "b", "next"), edge("b", "a", "next")],
    });
    let manual = json!({ "kind": "manual" });

    app.post("/workflows/import")
        .acting_as(&owner)
        .json(export(cycle, manual.clone(), 1))
        .await
        .assert_invalid(&["export"]);
    app.post("/workflows/import")
        .acting_as(&owner)
        .json(export(json!(WorkflowGraph::starter()), manual.clone(), 2))
        .await
        .assert_invalid(&["export"]);
    app.post("/workflows/import")
        .acting_as(&owner)
        .json(export(
            json!(WorkflowGraph::starter()),
            json!({ "kind": "schedule", "cron": "nope", "timezone": null }),
            1,
        ))
        .await
        .assert_invalid(&["trigger"]);
    app.post("/workflows/import")
        .acting_as(&owner)
        .json(json!({ "export": { "name": "no graph" } }))
        .await
        .assert_invalid(&["export"]);
    assert!(workflows_of(&owner).await?.is_empty());

    app.post("/workflows/import")
        .acting_as(&owner)
        .json(export(json!(WorkflowGraph::starter()), manual, 1))
        .await
        .assert_redirect();
    assert_eq!(workflows_of(&owner).await?.len(), 1);

    Ok(())
}

#[laravel::test]
async fn retention_keeps_the_newest_runs_and_every_active_run(app: Application) -> laravel::Result<()> {
    use app::jobs::PruneWorkflowRuns;
    use app::jobs::retention::KEPT_WORKFLOW_RUNS;
    use app::services::log_files::{self, LogKind};

    let owner = user("retention@example.com").await?;
    let busy = workflow_with(&owner, json!({ "kind": "manual" }), notify_chain()).await?;
    let quiet = named_workflow(&owner, "quiet", json!({ "kind": "manual" }), notify_chain()).await?;

    let mut made = Vec::new();
    for index in 0..(KEPT_WORKFLOW_RUNS + 5) {
        let status = match index {
            0 => WorkflowRunStatus::Waiting,
            1 => WorkflowRunStatus::Running,
            _ => WorkflowRunStatus::Succeeded,
        };
        let mut run = create!(WorkflowRun {
            workflow_id: busy.id,
            status: status,
            trigger_kind: WorkflowTriggerKind::Manual,
        })
        .await?;
        let path = LogKind::WorkflowRun.path(run.id);
        log_files::write(&path, "output").await?;
        update!(run {
            log_path: Some(path.as_str())
        })
        .await?;
        create!(WorkflowRunStep {
            workflow_run_id: run.id,
            node_id: "trigger",
            kind: app::models::WorkflowStepKind::Trigger,
            status: WorkflowStepStatus::Succeeded,
        })
        .await?;
        made.push(run);
    }
    let few = create!(WorkflowRun {
        workflow_id: quiet.id,
        status: WorkflowRunStatus::Succeeded,
        trigger_kind: WorkflowTriggerKind::Manual,
    })
    .await?;

    app.job(PruneWorkflowRuns).await.assert_succeeded();

    let left = runs_of(&busy).await?;
    let left_ids: Vec<u64> = left.iter().map(|run| run.id).collect();
    // The two active runs are the oldest, yet survive next to the newest 100.
    assert!(left_ids.contains(&made[0].id) && left_ids.contains(&made[1].id));
    assert_eq!(left.len() as u64, KEPT_WORKFLOW_RUNS + 2);
    for old in &made[2..5] {
        assert!(!left_ids.contains(&old.id));
        assert!(!log_files::resolve(old.log_path.as_deref().unwrap()).unwrap().exists());
        let steps = WorkflowRunStep::query()
            .filter(WorkflowRunStep::workflow_run_id.eq(old.id))
            .count()
            .await?;
        assert_eq!(steps, 0);
    }
    for kept in [&made[0], &made[1], &made[5], made.last().unwrap()] {
        assert!(log_files::resolve(kept.log_path.as_deref().unwrap()).unwrap().exists());
        let steps = WorkflowRunStep::query()
            .filter(WorkflowRunStep::workflow_run_id.eq(kept.id))
            .count()
            .await?;
        assert_eq!(steps, 1);
    }
    assert!(WorkflowRun::find(few.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn event_triggers_must_point_at_resources_of_the_active_workspace(app: Application) -> laravel::Result<()> {
    let owner = user("trigger-scope@example.com").await?;
    let outsider = user("trigger-outsider@example.com").await?;
    let own = service_in(&owner, None, "own-app").await?;
    let foreign = service_in(&outsider, None, "foreign-app").await?;
    let workflow = workflow_with(&owner, json!({ "kind": "manual" }), json!(WorkflowGraph::starter())).await?;
    let url = format!("/workflows/{}", workflow.id);

    for trigger in [
        json!({ "kind": "service_down", "service_id": 999_999 }),
        json!({ "kind": "service_down", "service_id": foreign.id }),
        json!({ "kind": "deploy_finished", "project_id": foreign.project_id }),
        json!({ "kind": "git_push", "server_id": 999_999 }),
        json!({ "kind": "backup_failed", "server_id": 999_999 }),
        json!({ "kind": "server_offline", "server_id": 999_999 }),
    ] {
        app.patch(&url)
            .acting_as(&owner)
            .json(json!({ "trigger": trigger }))
            .await
            .assert_invalid(&["trigger"]);
    }
    assert_eq!(
        Workflow::find_or_fail(workflow.id).await?.trigger.0,
        WorkflowTrigger::Manual
    );

    app.patch(&url)
        .acting_as(&owner)
        .json(json!({ "trigger": { "kind": "service_down", "service_id": own.id } }))
        .await
        .assert_redirect();
    assert_eq!(
        Workflow::find_or_fail(workflow.id).await?.trigger.0,
        serde_json::from_value::<WorkflowTrigger>(json!({ "kind": "service_down", "service_id": own.id })).unwrap()
    );

    Ok(())
}
