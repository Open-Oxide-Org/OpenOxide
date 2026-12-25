//! Regressions for bugs found in the workflow audit. None of these need Docker.

#[path = "support/workflow.rs"]
mod helpers;

use app::events::{ServiceDown, WorkflowRunChanged};
use app::jobs::{RunServiceBackup, RunWorkflow};
use app::models::{
    Deployment, DeploymentStatus, InAppNotification, RunSignal, ServiceKind, Workflow, WorkflowRun, WorkflowRunStatus,
    WorkflowRunStep, WorkflowStepStatus, Workspace,
};
use helpers::*;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::{broadcast, queue as queues};
use serde_json::{Value, json};
use std::time::Duration;

fn delay(amount: u64, unit: &str) -> Value {
    json!({ "kind": "delay", "amount": amount, "unit": unit })
}

/// Parks a run of `first → pause → last` at its delay.
async fn parked(app: &Application, name: &str) -> laravel::Result<(Workflow, WorkflowRun)> {
    let owner = user(&format!("{name}@example.com")).await?;
    let graph = chain(&[
        ("first", inbox("First")),
        ("pause", delay(2, "hours")),
        ("last", inbox("Last")),
    ]);
    let workflow = manual(&owner, name, graph).await?;
    let run = run_now(app, &workflow, json!({})).await?;
    assert_eq!(run.status, WorkflowRunStatus::Waiting);
    Ok((workflow, run))
}

async fn wake(app: &Application, run_id: u64) -> laravel::Result<WorkflowRun> {
    update!(WorkflowRun::query().filter(WorkflowRun::id.eq(run_id)) {
        wake_at: Some(laravel::now() - 1.minutes()),
    })
    .await?;
    assert_eq!(app::actions::workflows::wake_due_runs().await?, 1);
    app.job(RunWorkflow { run_id }).await.assert_succeeded();
    WorkflowRun::find_or_fail(run_id).await
}

async fn inbox_titles() -> laravel::Result<Vec<String>> {
    Ok(InAppNotification::query()
        .order_by(InAppNotification::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|notification| notification.title)
        .collect())
}

#[laravel::test]
async fn workflow_runs_never_share_a_queue_with_the_jobs_they_wait_for(_app: Application) -> laravel::Result<()> {
    let queue = queues::fake();
    RunWorkflow { run_id: 1 }.dispatch().await?;
    RunServiceBackup {
        backup_id: 1,
        run_id: "run".into(),
        operation: app::jobs::BackupOperation::Backup,
    }
    .dispatch()
    .await?;
    queue.assert_pushed_where::<RunWorkflow>(|job| job.queue() == "workflows");
    queue.assert_pushed_where::<RunServiceBackup>(|job| job.queue() != "workflows");
    Ok(())
}

#[laravel::test]
async fn editing_a_workflow_while_it_waits_leaves_the_run_on_the_graph_it_started_with(
    app: Application,
) -> laravel::Result<()> {
    let _queue = queues::fake();
    for edited in [
        chain(&[("first", inbox("First")), ("last", inbox("Last"))]),
        chain(&[
            ("inserted", inbox("Inserted")),
            ("first", inbox("First")),
            ("pause", delay(2, "hours")),
            ("last", inbox("Edited")),
        ]),
    ] {
        InAppNotification::query().delete().await?;
        let (mut workflow, run) = parked(&app, &format!("edit-{}", edited["nodes"].as_array().unwrap().len())).await?;
        update!(workflow {
            graph: serde_json::from_value::<workflow::WorkflowGraph>(edited).unwrap(),
        })
        .await?;

        let run = wake(&app, run.id).await?;

        assert_eq!(run.status, WorkflowRunStatus::Succeeded);
        assert_eq!(inbox_titles().await?, ["First", "Last"]);
        assert_eq!(step_of(run.id, "last").await?.status, WorkflowStepStatus::Succeeded);
    }
    Ok(())
}

#[laravel::test]
async fn an_unreadable_checkpoint_fails_the_run_without_repeating_a_step(app: Application) -> laravel::Result<()> {
    let _queue = queues::fake();
    let (_, run) = parked(&app, "damaged").await?;
    update!(WorkflowRun::query().filter(WorkflowRun::id.eq(run.id)) { checkpoint: Some("{broken") }).await?;

    let run = wake(&app, run.id).await?;

    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert_eq!(
        inbox_titles().await?.iter().filter(|title| *title == "First").count(),
        1
    );
    assert_eq!(step_of(run.id, "pause").await?.status, WorkflowStepStatus::Skipped);
    Ok(())
}

#[test]
fn a_failed_status_read_does_not_stop_a_run() {
    let lookup = |status| RunSignal::from_lookup::<()>(status);
    assert_eq!(lookup(Ok(Some(WorkflowRunStatus::Running))), RunSignal::Running);
    assert_eq!(lookup(Ok(Some(WorkflowRunStatus::Cancelled))), RunSignal::Stopped);
    assert_eq!(lookup(Ok(None)), RunSignal::Stopped);
    assert_eq!(lookup(Err(())), RunSignal::Unknown);
}

#[laravel::test]
async fn cancelling_a_waiting_run_closes_its_delay_step_and_tells_open_pages(app: Application) -> laravel::Result<()> {
    let _queue = queues::fake();
    let (_, run) = parked(&app, "cancel-waiting").await?;
    let broadcasts = broadcast::fake();

    app::actions::workflows::cancel_run(run.id).await?;

    assert_eq!(step_of(run.id, "pause").await?.status, WorkflowStepStatus::Skipped);
    broadcasts.assert_broadcasted_times::<WorkflowRunChanged>(1);
    Ok(())
}

#[laravel::test]
async fn closing_a_failed_run_closes_its_steps_and_sub_runs(app: Application) -> laravel::Result<()> {
    let _queue = queues::fake();
    let (workflow, run) = parked(&app, "lost-worker").await?;
    let child = app::actions::workflows::create_sub_run(&run, &workflow).await?;
    update!(WorkflowRunStep::query().filter(
        WorkflowRunStep::workflow_run_id.eq(run.id) & WorkflowRunStep::node_id.eq("pause")
    ) {
        status: WorkflowStepStatus::Running,
    })
    .await?;
    let broadcasts = broadcast::fake();

    assert!(app::actions::workflows::close_run(run.id, WorkflowRunStatus::Failed).await?);

    assert_eq!(
        WorkflowRun::find_or_fail(child.id).await?.status,
        WorkflowRunStatus::Failed
    );
    assert_eq!(step_of(run.id, "pause").await?.status, WorkflowStepStatus::Failed);
    assert_eq!(step_of(run.id, "last").await?.status, WorkflowStepStatus::Skipped);
    broadcasts.assert_broadcasted_times::<WorkflowRunChanged>(2);
    assert!(!app::actions::workflows::close_run(run.id, WorkflowRunStatus::Failed).await?);
    Ok(())
}

#[laravel::test]
async fn a_resumed_run_keeps_the_time_it_first_started(app: Application) -> laravel::Result<()> {
    let _queue = queues::fake();
    let (_, run) = parked(&app, "started-at").await?;
    let earlier = laravel::now() - 3.hours();
    update!(WorkflowRun::query().filter(WorkflowRun::id.eq(run.id)) { started_at: Some(earlier.clone()) }).await?;

    let run = wake(&app, run.id).await?;

    assert_eq!(run.started_at.unwrap().as_second(), earlier.timestamp().as_second());
    Ok(())
}

#[laravel::test]
async fn a_skipped_step_reads_as_skipped_in_later_conditions(app: Application) -> laravel::Result<()> {
    let owner = user("skipped@example.com").await?;
    let _queue = queues::fake();
    let graph = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("gate", json!({ "kind": "condition", "left": "a", "operator": "equals", "right": "b" })),
            node("never", inbox("Never")),
            node("check", json!({ "kind": "condition", "left": "{{steps.never.status}}", "operator": "equals", "right": "skipped" })),
            node("seen", inbox("Seen")),
        ],
        "edges": [
            edge("trigger", "gate", "next"),
            edge("gate", "never", "true"),
            edge("gate", "check", "false"),
            edge("never", "check", "next"),
            edge("check", "seen", "true"),
        ],
    });
    let workflow = manual(&owner, "skipped", graph).await?;

    run_now(&app, &workflow, json!({})).await?;

    assert_eq!(inbox_titles().await?, ["Seen"]);
    Ok(())
}

#[laravel::test]
async fn pausing_a_schedule_during_a_run_sticks(app: Application) -> laravel::Result<()> {
    let owner = user("pause@example.com").await?;
    let _queue = queues::fake();
    let graph = chain(&[("short", delay(3, "seconds"))]);
    let workflow = workflow_named(
        &owner,
        "paused",
        json!({ "kind": "schedule", "cron": "* * * * *" }),
        graph,
    )
    .await?;
    let run = queue(&workflow, json!({})).await?;

    let (job, paused) = tokio::join!(app.job(RunWorkflow { run_id: run.id }).into_future(), async {
        tokio::time::sleep(Duration::from_millis(800)).await;
        app.patch(format!("/workflows/{}", workflow.id))
            .acting_as(&owner)
            .json(json!({ "enabled": false }))
            .await
    });
    job.assert_succeeded();
    paused.assert_redirect();

    assert!(Workflow::find_or_fail(workflow.id).await?.next_run_at.is_none());
    Ok(())
}

#[laravel::test]
async fn a_deleted_workflow_ends_its_run_quietly(app: Application) -> laravel::Result<()> {
    let owner = user("deleted@example.com").await?;
    let _queue = queues::fake();
    let workflow = manual(&owner, "deleted", chain(&[("short", delay(3, "seconds"))])).await?;
    let run = queue(&workflow, json!({})).await?;

    let (job, deleted) = tokio::join!(app.job(RunWorkflow { run_id: run.id }).into_future(), async {
        tokio::time::sleep(Duration::from_millis(800)).await;
        app.delete(format!("/workflows/{}", workflow.id))
            .acting_as(&owner)
            .await
    });

    deleted.assert_redirect();
    job.assert_succeeded();
    Ok(())
}

#[laravel::test]
async fn a_shared_workflow_keeps_working_after_its_owner_switches_workspace(app: Application) -> laravel::Result<()> {
    let owner = user("switcher@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let elsewhere = Workspace::open(&owner, "Elsewhere", false).await?;
    let colleague = user("colleague@example.com").await?;
    let mut shared = service_in(&colleague, Some(team.id), "shared").await?;
    update!(shared { name: "api" }).await?;
    let _queue = queues::fake();
    let graph = chain(&[("backup", json!({ "kind": "backup_service", "service_id": shared.id }))]);
    let mut workflow = manual(&owner, "shared", graph).await?;
    update!(workflow {
        workspace_id: Some(team.id)
    })
    .await?;
    elsewhere.switch_to(&owner).await?;

    let run = run_now(&app, &workflow, json!({})).await?;

    let log = run.output().await;
    assert!(log.contains("api has no backup rule"), "{log}");
    Ok(())
}

#[laravel::test]
async fn a_long_delay_inside_a_sub_workflow_fails_at_once(app: Application) -> laravel::Result<()> {
    let owner = user("nested-delay@example.com").await?;
    let _queue = queues::fake();
    let child = manual(&owner, "sleepy", chain(&[("pause", delay(2, "hours"))])).await?;
    let parent = manual(
        &owner,
        "parent",
        chain(&[("sub", json!({ "kind": "run_workflow", "workflow_id": child.id }))]),
    )
    .await?;

    let run = run_now(&app, &parent, json!({})).await?;

    assert_eq!(run.status, WorkflowRunStatus::Failed);
    let log = runs_of(&child).await?[0].output().await;
    assert!(log.contains("at most 600s"), "{log}");
    Ok(())
}

#[laravel::test]
async fn saving_refuses_delays_and_timeouts_no_run_could_honour(app: Application) -> laravel::Result<()> {
    let owner = user("limits@example.com").await?;
    let workflow = manual(&owner, "limits", chain(&[])).await?;
    for step in [
        delay(u64::MAX / 2, "hours"),
        json!({ "kind": "run_command", "server_id": null, "command": "true", "timeout_secs": 7200 }),
    ] {
        app.patch(format!("/workflows/{}", workflow.id))
            .acting_as(&owner)
            .json(json!({ "graph": chain(&[("step", step)]) }))
            .await
            .assert_invalid(&["graph"]);
    }
    Ok(())
}

#[laravel::test]
async fn a_request_keeps_the_content_type_its_author_set(app: Application) -> laravel::Result<()> {
    let owner = user("content@example.com").await?;
    let _queue = queues::fake();
    let http = laravel::http::client::fake();
    let post = |headers: Value| json!({ "kind": "http_request", "method": "post", "url": "https://hooks.example.com/x", "headers": headers, "body": "a=1" });
    let graph = chain(&[
        (
            "form",
            post(json!({ "Content-Type": "application/x-www-form-urlencoded" })),
        ),
        ("plain", post(json!({}))),
    ]);
    let workflow = manual(&owner, "content", graph).await?;

    run_now(&app, &workflow, json!({})).await?;

    for sent in ["application/x-www-form-urlencoded", "application/json"] {
        http.assert_sent(move |request| request.has_header("content-type", sent));
    }
    http.assert_sent_count(2);
    Ok(())
}

#[laravel::test]
async fn rolling_back_twice_never_restores_the_release_that_was_abandoned(app: Application) -> laravel::Result<()> {
    let owner = user("rollback@example.com").await?;
    let _queue = queues::fake();
    let mut service = service_in(&owner, None, "rollback").await?;
    let server = create!(app::models::Server {
        user_id: owner.id,
        name: "host",
        host: "127.0.0.1",
    })
    .await?;
    update!(service {
        kind: ServiceKind::App,
        server_id: Some(server.id),
    })
    .await?;
    let release = async |rollback_of: Option<u64>, rollbackable: bool| {
        create!(Deployment {
            service_id: service.id,
            status: DeploymentStatus::Succeeded,
            rollbackable: rollbackable,
            rollback_of_id: rollback_of,
            image_ref: Some("web:1"),
        })
        .await
    };
    let first = release(None, true).await?;
    let good = release(None, true).await?;
    release(None, false).await?;
    let bad = release(None, true).await?;
    release(Some(good.id), true).await?;
    let graph = chain(&[(
        "back",
        json!({ "kind": "resource_action", "target": { "resource": "service", "id": service.id, "action": "rollback" } }),
    )]);
    let workflow = manual(&owner, "rollback", graph).await?;

    let run = run_now(&app, &workflow, json!({})).await?;

    let log = run.output().await;
    let started = step_of(run.id, "back").await?.deployment_id.expect(&log);
    let started = Deployment::find_or_fail(started).await?;
    assert_eq!(started.rollback_of_id, Some(first.id), "{log}");
    assert_ne!(started.rollback_of_id, Some(bad.id));
    Ok(())
}

#[laravel::test]
async fn a_deployment_does_not_start_the_workflow_that_made_it(_app: Application) -> laravel::Result<()> {
    let owner = user("loop@example.com").await?;
    let team = Workspace::open(&owner, "Loop", false).await?;
    let owner = app::models::User::find_or_fail(owner.id).await?;
    let service = service_in(&owner, Some(team.id), "loop").await?;
    let _queue = queues::fake();
    let deployer = workflow_named(
        &owner,
        "redeploy",
        json!({ "kind": "deploy_finished" }),
        chain(&[("deploy", inbox("x"))]),
    )
    .await?;
    let watcher = workflow_named(&owner, "watch", json!({ "kind": "deploy_finished" }), chain(&[])).await?;
    let healer = workflow_named(
        &owner,
        "heal",
        json!({ "kind": "service_down" }),
        chain(&[("deploy", inbox("x"))]),
    )
    .await?;
    for workflow in [&deployer, &healer] {
        let run = queue(workflow, json!({})).await?;
        let deployment = create!(Deployment {
            service_id: service.id,
            status: DeploymentStatus::Failed,
        })
        .await?;
        update!(WorkflowRunStep::query().filter(WorkflowRunStep::workflow_run_id.eq(run.id)) {
            deployment_id: Some(deployment.id),
        })
        .await?;
        // The run has no steps until a worker starts it.
        create!(WorkflowRunStep {
            workflow_run_id: run.id,
            node_id: "deploy",
            kind: app::models::WorkflowStepKind::DeployService,
            status: WorkflowStepStatus::Running,
            deployment_id: Some(deployment.id),
        })
        .await?;
        app::actions::workflows::close_run(run.id, WorkflowRunStatus::Succeeded).await?;

        if workflow.id == deployer.id {
            app::events::DeploymentFinished {
                user_id: owner.id,
                service_id: service.id,
                service_name: service.name.clone(),
                deployment_id: deployment.id,
                status: "failed".into(),
                summary: String::new(),
            }
            .dispatch()
            .await?;
        } else {
            ServiceDown {
                service_id: service.id,
                reason: "deploy failed".into(),
            }
            .dispatch()
            .await?;
        }
    }

    assert_eq!(runs_of(&deployer).await?.len(), 1, "it started the deployment");
    assert_eq!(runs_of(&watcher).await?.len(), 1, "others still hear of it");
    assert_eq!(runs_of(&healer).await?.len(), 1, "it caused the outage");
    Ok(())
}

#[laravel::test]
async fn the_next_run_fires_on_either_day_field_as_the_scheduler_does(app: Application) -> laravel::Result<()> {
    app.travel_to("2027-01-01T12:00:00Z".parse::<laravel::time::Timestamp>().unwrap());
    // 1 January 2027 is a Friday: the next Monday is the 4th, the next 15th is later.
    let next = app::actions::workflows::next_run_after_now("0 0 15 * 1", None).unwrap();
    assert_eq!(next.to_string(), "2027-01-04T00:00:00Z");
    Ok(())
}

#[laravel::test]
async fn every_method_sends_its_templated_parts_to_a_real_server(app: Application) -> laravel::Result<()> {
    use wiremock::matchers::{body_string, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    for verb in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
        Mock::given(method(verb))
            .and(path("/hook/main"))
            .and(header("x-commit", "abc"))
            .respond_with(ResponseTemplate::new(200).set_body_string(verb))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/body"))
        .and(body_string(r#"{"ref":"main"}"#))
        .respond_with(ResponseTemplate::new(503).set_body_string("try later"))
        .expect(1)
        .mount(&server)
        .await;
    let owner = user("methods@example.com").await?;
    let _queue = queues::fake();
    let request = |verb: &str| {
        json!({
            "kind": "http_request",
            "method": verb,
            "url": format!("{}/hook/{{{{trigger.branch}}}}", server.uri()),
            "headers": { "x-commit": "{{trigger.commit}}" },
        })
    };
    let workflow = manual(
        &owner,
        "methods",
        chain(&[
            ("a", request("get")),
            ("b", request("post")),
            ("c", request("put")),
            ("d", request("patch")),
            ("e", request("delete")),
            (
                "f",
                json!({ "kind": "http_request", "method": "post", "url": format!("{}/body", server.uri()), "body": r#"{"ref":"{{trigger.branch}}"}"# }),
            ),
        ]),
    )
    .await?;

    let run = run_now(&app, &workflow, json!({ "branch": "main", "commit": "abc" })).await?;

    let log = run.output().await;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(log.contains("HTTP 503"), "{log}");
    assert_eq!(step_of(run.id, "e").await?.status, WorkflowStepStatus::Succeeded);
    server.verify().await;
    Ok(())
}

#[laravel::test]
async fn a_refused_connection_or_unusable_request_takes_the_error_edge(app: Application) -> laravel::Result<()> {
    let owner = user("unreachable@example.com").await?;
    let _queue = queues::fake();
    for (name, config) in [
        (
            "refused",
            json!({ "kind": "http_request", "url": "http://127.0.0.1:1/" }),
        ),
        ("empty", json!({ "kind": "http_request", "url": "" })),
        (
            "header",
            json!({ "kind": "http_request", "url": "http://127.0.0.1:1/", "headers": { "bad header": "x" } }),
        ),
    ] {
        let graph = json!({
            "nodes": [
                node("trigger", json!({ "kind": "trigger" })),
                node("call", config),
                node("caught", inbox(name)),
            ],
            "edges": [edge("trigger", "call", "next"), edge("call", "caught", "error")],
        });
        let run = run_now(&app, &manual(&owner, name, graph).await?, json!({})).await?;
        assert_eq!(
            run.status,
            WorkflowRunStatus::Succeeded,
            "{name}: {}",
            run.output().await
        );
    }
    assert_eq!(inbox_titles().await?, ["refused", "empty", "header"]);
    Ok(())
}

#[laravel::test]
async fn every_template_runs_and_its_export_imports_back(app: Application) -> laravel::Result<()> {
    let owner = user("templates@example.com").await?;
    let service = service_in(&owner, None, "templated").await?;
    let _queue = queues::fake();
    let _http = laravel::http::client::fake();
    for template in workflow::TemplateId::ALL {
        app.post("/workflow-templates")
            .acting_as(&owner)
            .json(json!({ "template": template, "service_id": service.id }))
            .await
            .assert_redirect();
        let workflow = Workflow::query()
            .order_by(Workflow::id.desc())
            .first()
            .await?
            .expect("created");

        let run = run_now(&app, &workflow, json!({})).await?;
        let steps = steps_of(run.id).await?;
        assert!(run.finished_at.is_some(), "{template:?}: {}", run.output().await);
        assert!(
            steps
                .iter()
                .all(|step| !matches!(step.status, WorkflowStepStatus::Pending | WorkflowStepStatus::Running)),
            "{template:?}"
        );

        let export = serde_json::to_value(app::actions::workflows::export_of(&workflow))?;
        app.post("/workflows/import")
            .acting_as(&owner)
            .json(json!({ "export": export }))
            .await
            .assert_redirect();
        let copy = Workflow::query()
            .order_by(Workflow::id.desc())
            .first()
            .await?
            .expect("imported");
        assert_eq!(copy.name, format!("{} (2)", workflow.name));
        assert_eq!(copy.graph.0, workflow.graph.0);
    }
    Ok(())
}

#[laravel::test]
async fn the_webhook_is_rate_limited_and_refuses_while_a_run_is_active(app: Application) -> laravel::Result<()> {
    let owner = user("limited@example.com").await?;
    let mut workflow = workflow_named(&owner, "hook", json!({ "kind": "webhook" }), chain(&[])).await?;
    update!(workflow {
        webhook_hash: Some("limited-hash")
    })
    .await?;
    let _queue = queues::fake();

    app.post("/webhooks/workflows/limited-hash").await.assert_status(202);
    app.post("/webhooks/workflows/limited-hash").await.assert_status(409);
    for _ in 0..118 {
        app.post("/webhooks/workflows/limited-hash").await;
    }
    app.post("/webhooks/workflows/limited-hash").await.assert_status(429);
    Ok(())
}

#[laravel::test]
async fn two_scheduler_ticks_wake_a_waiting_run_once_and_two_delays_park_twice(
    app: Application,
) -> laravel::Result<()> {
    let owner = user("twice@example.com").await?;
    let queue = queues::fake();
    let workflow = manual(
        &owner,
        "twice",
        chain(&[
            ("one", delay(1, "hours")),
            ("two", delay(1, "hours")),
            ("done", inbox("Done")),
        ]),
    )
    .await?;
    let run = run_now(&app, &workflow, json!({})).await?;
    update!(WorkflowRun::query().filter(WorkflowRun::id.eq(run.id)) {
        wake_at: Some(laravel::now() - 1.minutes()),
    })
    .await?;

    let (first, second) = tokio::join!(
        app::actions::workflows::wake_due_runs(),
        app::actions::workflows::wake_due_runs()
    );
    assert_eq!(first? + second?, 1);
    queue.assert_pushed_times::<RunWorkflow>(2);
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Waiting
    );

    let run = wake(&app, run.id).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    assert_eq!(inbox_titles().await?, ["Done"]);
    Ok(())
}

#[laravel::test]
async fn a_server_that_goes_offline_starts_its_workflows(_app: Application) -> laravel::Result<()> {
    let owner = user("offline@example.com").await?;
    let server = create!(app::models::Server {
        user_id: owner.id,
        name: "edge",
        host: "127.0.0.1",
    })
    .await?;
    let _queue = queues::fake();
    let trigger = json!({ "kind": "server_offline", "server_id": server.id });
    let workflow = workflow_named(&owner, "offline", trigger, chain(&[])).await?;

    app::events::AgentStale {
        server_id: server.id,
        user_id: owner.id,
        server_name: server.name.clone(),
        reason: "no heartbeat".into(),
    }
    .dispatch()
    .await?;

    assert_eq!(runs_of(&workflow).await?.len(), 1);
    Ok(())
}

fn resource(target: Value) -> Value {
    json!({ "kind": "resource_action", "target": target })
}

#[laravel::test]
async fn a_certificate_step_renews_a_self_signed_one_and_refuses_an_issued_one(
    app: Application,
) -> laravel::Result<()> {
    let owner = user("certs@example.com").await?;
    let _queue = queues::fake();
    let certificate = async |name: &str, source: &str| {
        create!(app::models::Certificate {
            user_id: owner.id,
            name: name,
            source: source,
            domains: Some("app.example.com"),
            certificate_path: name,
            certificate_data: "old",
            private_key_encrypted: "old-key",
        })
        .await
    };
    let own = certificate("own", "self_signed").await?;
    let issued = certificate("issued", "uploaded").await?;
    let renew = |id: u64| resource(json!({ "resource": "certificate", "id": id, "action": "renew" }));
    let workflow = manual(
        &owner,
        "certs",
        chain(&[("own", renew(own.id)), ("issued", renew(issued.id))]),
    )
    .await?;

    let run = run_now(&app, &workflow, json!({})).await?;

    let log = run.output().await;
    assert_eq!(
        step_of(run.id, "own").await?.status,
        WorkflowStepStatus::Succeeded,
        "{log}"
    );
    assert_eq!(
        step_of(run.id, "issued").await?.status,
        WorkflowStepStatus::Failed,
        "{log}"
    );
    let renewed = app::models::Certificate::find_or_fail(own.id).await?;
    assert!(renewed.certificate_data.starts_with("-----BEGIN CERTIFICATE-----"));
    Ok(())
}

#[laravel::test]
async fn only_a_panel_admin_queues_a_panel_backup_from_a_step(app: Application) -> laravel::Result<()> {
    let admin = user("panel-admin@example.com").await?;
    let member = user("panel-member@example.com").await?;
    let queue = queues::fake();
    let destination = create!(app::models::Destination {
        user_id: admin.id,
        name: "s3",
        provider: "custom",
        bucket: "backups",
        access_key: "access",
        secret_access_key: "secret",
    })
    .await?;
    create!(app::models::PanelBackup {
        user_id: admin.id,
        destination_id: destination.id,
    })
    .await?;
    let graph = || {
        chain(&[(
            "panel",
            resource(json!({ "resource": "panel_backup", "action": "run" })),
        )])
    };

    let refused = run_now(&app, &manual(&member, "member-panel", graph()).await?, json!({})).await?;
    assert_eq!(refused.status, WorkflowRunStatus::Failed);
    queue.assert_not_pushed::<app::jobs::RunPanelBackup>();

    let run = run_now(&app, &manual(&admin, "admin-panel", graph()).await?, json!({})).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{}", run.output().await);
    queue.assert_pushed_times::<app::jobs::RunPanelBackup>(1);
    Ok(())
}

#[laravel::test]
async fn a_dns_sync_step_pulls_the_zones_records_from_the_provider(app: Application) -> laravel::Result<()> {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    app.swap(app::services::dns::Dns::at(server.uri()));
    Mock::given(method("GET"))
        .and(path("/zones/z1/dns_records"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "success": true,
            "result": [{ "id": "r1", "type": "A", "name": "api.example.com", "content": "1.2.3.4", "ttl": 1 }],
        })))
        .mount(&server)
        .await;
    let owner = user("dns-step@example.com").await?;
    let _queue = queues::fake();
    let provider = create!(app::models::DnsProvider {
        user_id: owner.id,
        name: "cf",
        provider_type: "CLOUDFLARE",
        config: r#"{"apiToken":"secret"}"#,
    })
    .await?;
    let zone = create!(app::models::DnsZone {
        dns_provider_id: provider.id,
        zone_id: "z1",
        name: "example.com",
    })
    .await?;
    let step = resource(json!({ "resource": "dns_zone", "id": zone.id, "action": "sync_records" }));
    let workflow = manual(&owner, "dns", chain(&[("sync", step)])).await?;

    let run = run_now(&app, &workflow, json!({})).await?;

    let log = run.output().await;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
    assert!(log.contains("Synced 1 records for example.com"), "{log}");
    Ok(())
}
