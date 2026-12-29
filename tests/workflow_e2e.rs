//! Workflow nodes against real machines: each test starts a throwaway `docker:dind` sandbox with its
//! own Docker daemon and an SSH server, so commands, deploys, service control, scaling and backups
//! happen for real without touching the host's containers.
//!
//! Run with `cargo test --test workflow_e2e -- --ignored --test-threads=1`. Sandboxes carry the label
//! `openoxide-e2e-workflow` and are removed when their test ends.

#[path = "support/workflow.rs"]
mod helpers;

use std::process::Command;
use std::time::{Duration, Instant};

use app::jobs::RunWorkflow;
use app::models::{
    DeployMode, Deployment, DeploymentStatus, Destination, InAppNotification, NotificationChannel, Project,
    ScheduleStatus, Server, ServerTransport, Service, ServiceBackup, ServiceKind, ServiceStatus, SshKey, User,
    Workflow, WorkflowRun, WorkflowRunStatus, WorkflowStepStatus,
};
use app::services::deploy::data_dir;
use helpers::*;
use laravel::model::{create, update};
use laravel::queue as queues;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const LABEL: &str = "openoxide-e2e-workflow";

/// Starts dockerd as the image does, with an SSH server beside it.
const BOOT: &str = "apk add --no-cache openssh rclone >/dev/null \
    && ssh-keygen -A >/dev/null \
    && mkdir -p /root/.ssh && echo \"$PUBLIC_KEY\" > /root/.ssh/authorized_keys \
    && sed -i 's/^root:!/root:*/' /etc/shadow \
    && /usr/sbin/sshd -p 2222 -o PermitRootLogin=yes \
    && exec dockerd-entrypoint.sh";

struct Machine {
    container: ContainerAsync<GenericImage>,
    server: Server,
}

impl Machine {
    async fn boot(app: &Application, owner: &User) -> laravel::Result<Self> {
        app.post("/ssh-keys")
            .acting_as(owner)
            .form([("name", "e2e-key"), ("generate", "true")])
            .await
            .assert_redirect_to("/ssh-keys");
        let key = SshKey::query()
            .filter(SshKey::user_id.eq(owner.id))
            .first()
            .await?
            .expect("a generated key");
        let container = GenericImage::new("docker", "dind")
            .with_exposed_port(2222.tcp())
            .with_wait_for(WaitFor::message_on_stderr("API listen on"))
            .with_entrypoint("sh")
            .with_cmd(["-c", BOOT])
            .with_env_var("PUBLIC_KEY", key.public_key.trim())
            .with_env_var("DOCKER_TLS_CERTDIR", "")
            .with_privileged(true)
            .with_label(LABEL, "true")
            .with_startup_timeout(Duration::from_secs(240))
            .start()
            .await
            .expect("the sandbox should start");
        let server = create!(Server {
            user_id: owner.id,
            workspace_id: owner.active_workspace_id,
            name: "sandbox",
            host: "127.0.0.1",
            port: i32::from(container.get_host_port_ipv4(2222).await.unwrap()),
            username: "root",
            ssh_key_id: Some(key.id),
            transport: ServerTransport::Ssh,
        })
        .await?;
        Ok(Self { container, server })
    }

    async fn sh(&self, script: &str) -> String {
        let mut result = self
            .container
            .exec(ExecCommand::new(["sh", "-c", script]))
            .await
            .expect("exec in the sandbox");
        let mut out = String::from_utf8_lossy(&result.stdout_to_vec().await.unwrap_or_default()).into_owned();
        out.push_str(&String::from_utf8_lossy(
            &result.stderr_to_vec().await.unwrap_or_default(),
        ));
        out.trim().to_string()
    }

    /// Whether a process whose command line is exactly `command` is running.
    async fn runs(&self, command: &str) -> bool {
        !self.sh(&format!("pgrep -xf '{command}' || true")).await.is_empty()
    }

    fn command(&self, command: &str) -> Value {
        json!({ "kind": "run_command", "server_id": self.server.id, "command": command, "timeout_secs": 60 })
    }
}

fn docker_missing() -> bool {
    !Command::new("docker")
        .arg("info")
        .output()
        .is_ok_and(|output| output.status.success())
}

async fn eventually_async<F, Fut>(what: &str, seconds: u64, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !check().await {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[laravel::test]
#[ignore = "needs Docker; run with --ignored"]
async fn commands_run_time_out_and_cancel_on_a_real_server(app: Application) -> laravel::Result<()> {
    if docker_missing() {
        return Ok(());
    }
    let owner = user("commands@example.com").await?;
    let machine = Machine::boot(&app, &owner).await?;
    let _queue = queues::fake();

    // Output, exit code and templates from one step to the next; multi-line shell and UTF-8.
    let workflow = manual(
        &owner,
        "basics",
        chain(&[
            (
                "one",
                machine.command("NAME=world\necho \"héllo $NAME\" | tr a-z A-Z\necho oops >&2"),
            ),
            (
                "two",
                machine.command("printf '%s' \"{{steps.one.output}}\" > /tmp/two; echo {{steps.one.exit_code}}"),
            ),
        ]),
    )
    .await?;
    let run = run_now(&app, &workflow, json!({})).await?;
    let log = run.output().await;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
    assert_eq!(step_of(run.id, "one").await?.exit_code, Some(0));
    assert!(log.contains("oops"), "{log}");
    let carried = machine.sh("cat /tmp/two").await;
    assert!(carried.contains("HéLLO WORLD"), "{carried}");

    // A failing command takes its error edge and keeps its exit code; without one the run fails.
    let handled = json!({
        "nodes": [
            node("trigger", json!({ "kind": "trigger" })),
            node("bad", machine.command("exit 7")),
            node("recover", machine.command("echo {{steps.bad.exit_code}} > /tmp/recovered")),
        ],
        "edges": [edge("trigger", "bad", "next"), edge("bad", "recover", "error")],
    });
    let run = run_now(&app, &manual(&owner, "handled", handled).await?, json!({})).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    assert_eq!(step_of(run.id, "bad").await?.exit_code, Some(7));
    assert_eq!(machine.sh("cat /tmp/recovered").await, "7");
    let unhandled = manual(&owner, "unhandled", chain(&[("bad", machine.command("exit 7"))])).await?;
    assert_eq!(
        run_now(&app, &unhandled, json!({})).await?.status,
        WorkflowRunStatus::Failed
    );
    assert!(
        InAppNotification::query()
            .get()
            .await?
            .iter()
            .any(|alert| alert.title.contains("unhandled failed"))
    );

    // A webhook value full of shell syntax arrives as text.
    let hostile = "x'; touch /tmp/pwned; echo \"$(touch /tmp/pwned)\" `touch /tmp/pwned`";
    let echo = manual(
        &owner,
        "hostile",
        chain(&[(
            "say",
            machine.command("echo {{trigger.b}} > /tmp/said; echo \"{{trigger.b}}\" >> /tmp/said"),
        )]),
    )
    .await?;
    let run = run_now(&app, &echo, json!({ "b": hostile })).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{}", run.output().await);
    assert_eq!(machine.sh("cat /tmp/said").await, format!("{hostile}\n{hostile}"));
    assert_eq!(machine.sh("ls /tmp/pwned 2>/dev/null || echo none").await, "none");

    // Huge output is cut in the log.
    let loud = manual(
        &owner,
        "loud",
        chain(&[("say", machine.command("head -c 200000 /dev/zero | tr '\\0' a"))]),
    )
    .await?;
    let run = run_now(&app, &loud, json!({})).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded);
    assert!(run.output().await.len() < 60_000);

    // A timeout stops the process on the server.
    let slow = manual(
        &owner,
        "timeout",
        chain(&[(
            "nap",
            json!({ "kind": "run_command", "server_id": machine.server.id, "command": "sleep 301", "timeout_secs": 2 }),
        )]),
    )
    .await?;
    let run = run_now(&app, &slow, json!({})).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed);
    assert!(run.output().await.contains("timed out"));
    eventually_async("the timed out process to stop", 10, || async {
        !machine.runs("sleep 301").await
    })
    .await;

    // Cancelling a run stops its process and skips the rest.
    let long = manual(
        &owner,
        "cancel",
        chain(&[
            ("nap", machine.command("sleep 302")),
            ("after", machine.command("touch /tmp/after")),
        ]),
    )
    .await?;
    let run = queue(&long, json!({})).await?;
    let (job, ()) = tokio::join!(app.job(RunWorkflow { run_id: run.id }).into_future(), async {
        eventually_async("the command to start", 30, || machine.runs("sleep 302")).await;
        app::actions::workflows::cancel_run(run.id).await.unwrap();
    });
    job.assert_succeeded();
    assert_eq!(
        WorkflowRun::find_or_fail(run.id).await?.status,
        WorkflowRunStatus::Cancelled
    );
    eventually_async("the cancelled process to stop", 10, || async {
        !machine.runs("sleep 302").await
    })
    .await;
    assert_eq!(step_of(run.id, "after").await?.status, WorkflowStepStatus::Skipped);

    // Cancelling a parent stops the command of a sub-workflow, at any depth.
    for depth in [1, 3] {
        let seconds = 310 + depth;
        let mut child = manual(
            &owner,
            &format!("leaf-{depth}"),
            chain(&[("nap", machine.command(&format!("sleep {seconds}")))]),
        )
        .await?;
        for level in 0..depth {
            child = manual(
                &owner,
                &format!("over-{depth}-{level}"),
                chain(&[("sub", json!({ "kind": "run_workflow", "workflow_id": child.id }))]),
            )
            .await?;
        }
        let run = queue(&child, json!({})).await?;
        let sleeping = format!("sleep {seconds}");
        let (job, ()) = tokio::join!(app.job(RunWorkflow { run_id: run.id }).into_future(), async {
            eventually_async("the nested command to start", 30, || machine.runs(&sleeping)).await;
            app::actions::workflows::cancel_run(run.id).await.unwrap();
        });
        job.assert_succeeded();
        eventually_async("the nested process to stop", 10, || async {
            !machine.runs(&sleeping).await
        })
        .await;
        let unfinished = WorkflowRun::query()
            .filter(WorkflowRun::status.is_in(WorkflowRunStatus::ACTIVE))
            .count()
            .await?;
        assert_eq!(unfinished, 0, "depth {depth}");
    }

    // The deepest allowed chain runs a real command on the default stack.
    let mut top = manual(
        &owner,
        "bottom",
        chain(&[("touch", machine.command("touch /tmp/deepest"))]),
    )
    .await?;
    for level in 1..workflow::MAX_SUBWORKFLOW_DEPTH {
        top = manual(
            &owner,
            &format!("deep-{level}"),
            chain(&[("sub", json!({ "kind": "run_workflow", "workflow_id": top.id }))]),
        )
        .await?;
    }
    let run = run_now(&app, &top, json!({})).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{}", run.output().await);
    assert_eq!(machine.sh("ls /tmp/deepest").await, "/tmp/deepest");

    // Servers that cannot be used fail the step with a reason.
    let stranger = user("commands-stranger@example.com").await?;
    for (name, server, reason) in [
        (
            "agent",
            (&owner, ServerTransport::Agent, 2222),
            "Agent is not connected",
        ),
        ("closed", (&owner, ServerTransport::Ssh, 1), "✘"),
        (
            "foreign",
            (&stranger, ServerTransport::Ssh, 2222),
            "not found in this workspace",
        ),
    ] {
        let (of, transport, port) = server;
        let server = create!(Server {
            user_id: of.id,
            name: name,
            host: "127.0.0.1",
            port: port,
            transport: transport,
            ssh_key_id: machine.server.ssh_key_id,
        })
        .await?;
        let graph = chain(&[(
            "run",
            json!({ "kind": "run_command", "server_id": server.id, "command": "true", "timeout_secs": 30 }),
        )]);
        let run = run_now(&app, &manual(&owner, name, graph).await?, json!({})).await?;
        let log = run.output().await;
        assert_eq!(run.status, WorkflowRunStatus::Failed, "{name}: {log}");
        assert!(log.contains(reason), "{name}: {log}");
    }

    Ok(())
}

/// Runs a one-step workflow and returns the run with its log.
async fn one(app: &Application, owner: &User, name: &str, config: Value) -> laravel::Result<(WorkflowRun, String)> {
    let workflow = manual(owner, name, chain(&[("step", config)])).await?;
    let run = run_now(app, &workflow, json!({})).await?;
    let log = run.output().await;
    Ok((run, log))
}

#[laravel::test]
#[ignore = "needs Docker; run with --ignored"]
async fn service_nodes_change_real_containers(app: Application) -> laravel::Result<()> {
    if docker_missing() {
        return Ok(());
    }
    // No queue fake: the sync queue runs the deployment inside the step, as a worker would beside it.
    let owner = user("services@example.com").await?;
    let machine = Machine::boot(&app, &owner).await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "e2e",
        slug: "wf-e2e",
        description: None::<String>,
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(machine.server.id),
        name: "web",
        kind: ServiceKind::App,
        image: Some("nginx:alpine"),
        port: 80,
    })
    .await?;
    let container = format!("openoxide-svc-{}", service.id);
    let state = async || {
        machine
            .sh(&format!(
                "docker inspect -f '{{{{.State.Status}}}} {{{{.Id}}}}' {container} 2>&1"
            ))
            .await
    };

    // A deploy that another workflow is told about, without starting itself again.
    let deploy = json!({ "kind": "deploy_service", "service_id": service.id });
    let follower = workflow_named(
        &owner,
        "follow-deploy",
        json!({ "kind": "deploy_finished", "outcome": "succeeded", "service_id": service.id }),
        chain(&[("told", inbox("Deployed {{trigger.deployment_id}}"))]),
    )
    .await?;
    let (run, log) = one(&app, &owner, "deploy", deploy.clone()).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
    assert!(state().await.starts_with("running"), "{}", state().await);
    assert_eq!(
        runs_of(&follower).await?.len(),
        1,
        "the real deployment announced itself"
    );
    let first = step_of(run.id, "step")
        .await?
        .deployment_id
        .expect("recorded deployment");

    // Stop, start and restart the real container.
    for (action, expected, status) in [
        ("stop", "exited", ServiceStatus::Stopped),
        ("start", "running", ServiceStatus::Running),
        ("restart", "running", ServiceStatus::Running),
    ] {
        let before = machine
            .sh(&format!("docker inspect -f '{{{{.State.StartedAt}}}}' {container}"))
            .await;
        let config = json!({ "kind": "service_control", "service_id": service.id, "action": action });
        let (run, log) = one(&app, &owner, action, config).await?;
        assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{action}: {log}");
        assert!(state().await.starts_with(expected), "{action}: {}", state().await);
        assert_eq!(Service::find_or_fail(service.id).await?.status, status, "{action}");
        if action == "restart" {
            let after = machine
                .sh(&format!("docker inspect -f '{{{{.State.StartedAt}}}}' {container}"))
                .await;
            assert_ne!(before, after);
        }
    }

    // A service that is being deployed refuses control.
    let pending = create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Running,
    })
    .await?;
    let stop = json!({ "kind": "service_control", "service_id": service.id, "action": "stop" });
    let (run, log) = one(&app, &owner, "busy", stop).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(state().await.starts_with("running"));
    pending.delete().await?;

    // Roll back to the release before the running one, then find nothing older to go back to.
    let mut changed = Service::find_or_fail(service.id).await?;
    update!(changed {
        image: Some("nginx:stable-alpine")
    })
    .await?;
    let (run, log) = one(&app, &owner, "second-release", deploy.clone()).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
    let rollback = json!({ "kind": "resource_action", "target": { "resource": "service", "id": service.id, "action": "rollback" } });
    let (run, log) = one(&app, &owner, "rollback", rollback.clone()).await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
    let rolled = step_of(run.id, "step").await?.deployment_id.expect("recorded rollback");
    let rolled = Deployment::find_or_fail(rolled).await?;
    assert_eq!(rolled.rollback_of_id, Some(first), "{log}");
    assert_eq!(rolled.status, DeploymentStatus::Succeeded, "{}", rolled.logs().await);
    let image = machine
        .sh(&format!("docker inspect -f '{{{{.Config.Image}}}}' {container}"))
        .await;
    assert!(!image.contains("stable"), "{image}");
    let (run, log) = one(&app, &owner, "rollback-again", rollback).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(log.contains("no earlier deployment"), "{log}");

    // A bad image takes the failure path with the build log. The old release keeps serving, so the
    // service is not down; one that never ran is.
    let down = workflow_named(
        &owner,
        "on-down",
        json!({ "kind": "service_down" }),
        chain(&[("told", inbox("Down: {{trigger.reason}}"))]),
    )
    .await?;
    let mut broken = Service::find_or_fail(service.id).await?;
    update!(broken {
        image: Some("openoxide/does-not-exist:nope")
    })
    .await?;
    let (run, log) = one(&app, &owner, "broken-deploy", deploy).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(log.contains("does-not-exist"), "{log}");
    assert!(state().await.starts_with("running"));
    assert!(runs_of(&down).await?.is_empty());
    let never = create!(Service {
        project_id: project.id,
        server_id: Some(machine.server.id),
        name: "never",
        kind: ServiceKind::App,
        image: Some("openoxide/does-not-exist:nope"),
        port: 80,
    })
    .await?;
    let config = json!({ "kind": "deploy_service", "service_id": never.id });
    let (run, log) = one(&app, &owner, "never-up", config).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert_eq!(runs_of(&down).await?.len(), 1, "{log}");

    // A missing container fails the step.
    machine.sh(&format!("docker rm -f {container}")).await;
    let restart = json!({ "kind": "service_control", "service_id": service.id, "action": "restart" });
    let (run, log) = one(&app, &owner, "gone", restart).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");

    // Scaling a service that is not on Swarm is refused.
    let scale = json!({ "kind": "swarm_scale", "service_id": service.id, "replicas": 2 });
    let (run, log) = one(&app, &owner, "not-swarm", scale).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(log.contains("Only Swarm services"), "{log}");

    // Swarm: scale a real service up and down to nothing.
    machine.sh("docker swarm init --advertise-addr 127.0.0.1").await;
    let replicated = create!(Service {
        project_id: project.id,
        server_id: Some(machine.server.id),
        name: "replicas",
        kind: ServiceKind::App,
        image: Some("nginx:alpine"),
        port: 80,
        deploy_mode: DeployMode::Swarm,
    })
    .await?;
    let (run, log) = one(
        &app,
        &owner,
        "swarm-deploy",
        json!({ "kind": "deploy_service", "service_id": replicated.id }),
    )
    .await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
    let name = format!("openoxide-svc-{}_app", replicated.id);
    let replicas = async || {
        machine
            .sh(&format!(
                "docker service ls --filter name={name} --format '{{{{.Replicas}}}}'"
            ))
            .await
    };
    for wanted in [3, 0, 1] {
        let scale = json!({ "kind": "swarm_scale", "service_id": replicated.id, "replicas": wanted });
        let (run, log) = one(&app, &owner, &format!("scale-{wanted}"), scale).await?;
        assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");
        eventually_async("the replica count", 60, || async {
            replicas().await == format!("{wanted}/{wanted}")
        })
        .await;
    }

    Ok(())
}

#[laravel::test]
#[ignore = "needs Docker; run with --ignored"]
async fn a_backup_step_stores_a_real_dump_and_reports_a_real_failure(app: Application) -> laravel::Result<()> {
    if docker_missing() {
        return Ok(());
    }
    let owner = user("backups@example.com").await?;
    let machine = Machine::boot(&app, &owner).await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "data",
        slug: "wf-data",
        description: None::<String>,
    })
    .await?;
    let database = create!(Service {
        project_id: project.id,
        server_id: Some(machine.server.id),
        name: "db",
        kind: ServiceKind::Database,
        db_kind: Some("postgres"),
        db_name: Some("shop"),
        db_user: Some("app"),
        db_password_encrypted: Some("e2e-password"),
        image: Some("postgres:16-alpine"),
        port: 5432,
    })
    .await?;
    let (run, log) = one(
        &app,
        &owner,
        "database-deploy",
        json!({ "kind": "deploy_service", "service_id": database.id }),
    )
    .await?;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}");

    let backup = json!({ "kind": "backup_service", "service_id": database.id });
    let (run, log) = one(&app, &owner, "no-rule", backup.clone()).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(log.contains("no backup rule"), "{log}");

    let started = machine
        .sh("docker run -d --name minio --network host -e MINIO_ROOT_USER=e2e-access -e MINIO_ROOT_PASSWORD=e2e-secret-key \
             --entrypoint sh pgsty/minio:latest -c 'mkdir -p /data/backups && exec minio server /data'")
        .await;
    eventually_async("minio to answer", 240, || async {
        machine
            .sh("wget -qO- http://127.0.0.1:9000/minio/health/live >/dev/null 2>&1 && echo up")
            .await
            == "up"
    })
    .await;
    let destination = create!(Destination {
        user_id: owner.id,
        name: "minio",
        provider: "MINIO",
        bucket: "backups",
        region: "us-east-1",
        endpoint: Some("http://127.0.0.1:9000"),
        access_key: "e2e-access",
        secret_access_key: "e2e-secret-key",
    })
    .await?;
    let good = create!(ServiceBackup {
        service_id: database.id,
        destination_id: Some(destination.id),
        name: "good",
        volume_name: data_dir(database.id).as_str(),
        db_type: Some("postgres"),
    })
    .await?;
    let (run, log) = one(&app, &owner, "backup", backup.clone()).await?;
    let why = ServiceBackup::find_or_fail(good.id).await?.last_output().await;
    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{log}\n{why:?}\n{started}");
    let stored = ServiceBackup::find_or_fail(good.id).await?;
    assert_eq!(stored.last_status, Some(ScheduleStatus::Succeeded));
    let listed = machine.sh("docker exec minio ls -R /data/backups").await;
    assert!(listed.contains(".gz"), "{listed}");

    // One broken rule fails the step and names both; a backup-failed workflow hears of it.
    let alarm = workflow_named(
        &owner,
        "on-backup-failed",
        json!({ "kind": "backup_failed", "service_id": database.id }),
        chain(&[("told", inbox("Backup failed"))]),
    )
    .await?;
    create!(ServiceBackup {
        service_id: database.id,
        destination_id: Some(destination.id),
        name: "broken",
        volume_name: data_dir(database.id).as_str(),
        db_type: Some("postgres"),
        database_name: Some("missing"),
    })
    .await?;
    let (run, log) = one(&app, &owner, "partial", backup).await?;
    assert_eq!(run.status, WorkflowRunStatus::Failed, "{log}");
    assert!(log.contains("good: backed up"), "{log}");
    assert!(log.contains("broken: failed"), "{log}");
    assert_eq!(runs_of(&alarm).await?.len(), 1);

    Ok(())
}

/// The mail an `axllent/mailpit` container received, through its API.
async fn mail(port: u16, path: &str) -> String {
    laravel::http::client::get(format!("http://127.0.0.1:{port}/api/v1/{path}"))
        .await
        .expect("mailpit answers")
        .text()
        .into_owned()
}

#[laravel::test]
#[ignore = "needs Docker; run with --ignored"]
async fn a_notify_step_sends_real_mail(app: Application) -> laravel::Result<()> {
    if docker_missing() {
        return Ok(());
    }
    let owner = user("mail@example.com").await?;
    let mailpit = GenericImage::new("axllent/mailpit", "latest")
        .with_exposed_port(1025.tcp())
        .with_exposed_port(8025.tcp())
        .with_wait_for(WaitFor::message_on_stdout("accessible via"))
        .with_label(LABEL, "true")
        .start()
        .await
        .expect("mailpit should start");
    let smtp = mailpit.get_host_port_ipv4(1025).await.unwrap();
    let api = mailpit.get_host_port_ipv4(8025).await.unwrap();
    app.post("/notification-channels")
        .acting_as(&owner)
        .json(json!({
            "name": "mail",
            "kind": "smtp",
            "config": {
                "smtp_host": "127.0.0.1",
                "smtp_port": smtp,
                "encryption": "none",
                "from_address": "alerts@openoxide.local",
                "to_addresses": "ops@openoxide.local",
            }
        }))
        .await
        .assert_redirect_to("/notification-channels");
    let channel = NotificationChannel::query().first().await?.expect("channel");
    let owner = User::find_or_fail(owner.id).await?;
    let _queue = queues::fake();
    let mut workflow: Workflow = manual(
        &owner,
        "mail",
        chain(&[(
            "send",
            json!({ "kind": "notify", "channel_id": channel.id, "title": "Release {{trigger.tag}}", "message": "shipped {{trigger.tag}}" }),
        )]),
    )
    .await?;
    update!(workflow {
        workspace_id: channel.workspace_id
    })
    .await?;

    let run = run_now(&app, &workflow, json!({ "tag": "v1.2.3" })).await?;

    assert_eq!(run.status, WorkflowRunStatus::Succeeded, "{}", run.output().await);
    let listed: Value = serde_json::from_str(&mail(api, "messages").await)?;
    assert!(
        listed["messages"][0]["Subject"]
            .as_str()
            .unwrap()
            .contains("Release v1.2.3"),
        "{listed}"
    );
    let id = listed["messages"][0]["ID"].as_str().unwrap().to_string();
    assert!(mail(api, &format!("message/{id}")).await.contains("shipped v1.2.3"));
    Ok(())
}
