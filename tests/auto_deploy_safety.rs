//! A bad release or a burst of pushes must not take down, or misreport, what is already serving.

use std::sync::atomic::{AtomicBool, Ordering};

use app::actions::deployments::start_pending;
use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Deployment, DeploymentStatus, Project, Server, ServerTransport,
    Service, ServiceKind, ServiceMount, ServiceStatus, User,
};
use app::services::deploy::{ComposeState, compose_state};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use os::docker::ComposeContainer;

struct Fixture {
    user: User,
    server: Server,
    service: Service,
}

/// A service that was deployed successfully before and is running.
async fn live_service(tag: &str, kind: ServiceKind) -> laravel::Result<Fixture> {
    let user = create!(User {
        name: "Deployer",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "safety",
        slug: format!("safety-{tag}"),
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: kind,
        image: Some("nginx:1.27"),
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some(if kind == ServiceKind::Compose { "RAW" } else { "DOCKER" }),
        compose_yaml: Some("services:\n  web:\n    image: nginx:next\n"),
        status: ServiceStatus::Running,
        last_deployed_at: Some(laravel::now()),
        auto_deploy: true,
    })
    .await?;

    Ok(Fixture { user, server, service })
}

async fn queued(service_id: u64) -> laravel::Result<Deployment> {
    create!(Deployment {
        service_id: service_id,
        status: DeploymentStatus::Queued,
    })
    .await
}

/// Runs the job while standing in for the host, and returns the commands the host was sent.
async fn run(
    f: &Fixture,
    deployment_id: u64,
    mut reply: impl FnMut(&str) -> (i32, String),
) -> laravel::Result<Vec<String>> {
    let job = DeployService { deployment_id };
    let done = AtomicBool::new(false);
    // Joined, not selected: the job must keep being polled while this side queries its one test connection.
    let working = async {
        let result = job.handle().await;
        done.store(true, Ordering::SeqCst);
        result
    };
    let answering = async {
        while !done.load(Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            let pending = AgentCommand::query()
                .filter(AgentCommand::server_id.eq(f.server.id))
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .order_by(AgentCommand::id.asc())
                .get()
                .await?;
            for mut command in pending {
                let (exit_code, output) = reply(&command.payload);
                let status = if exit_code == 0 {
                    AgentCommandStatus::Succeeded
                } else {
                    AgentCommandStatus::Failed
                };
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await?;
                update!(command {
                    status: status,
                    exit_code: Some(exit_code),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
        }

        Ok::<(), laravel::Error>(())
    };
    let (result, answered) = tokio::join!(working, answering);
    result?;
    answered?;

    Ok(AgentCommand::query()
        .filter(AgentCommand::server_id.eq(f.server.id))
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect())
}

/// A host running the service's container, on which new releases come up as `candidate`.
fn container_host(payload: &str, candidate: &str) -> (i32, String) {
    let listing = payload.contains(r#""container","ls""#);
    if listing && payload.contains("{{.State}}") {
        return (0, "running".into());
    }
    if listing && payload.contains("-previous$") {
        return (0, String::new());
    }
    if listing {
        return (0, "openoxide-svc-1".into());
    }
    if payload.contains("State.Status") {
        return (0, candidate.into());
    }
    (0, String::new())
}

fn position(commands: &[String], needle: &str) -> Option<usize> {
    commands.iter().position(|command| command.contains(needle))
}

#[laravel::test]
async fn pushes_during_a_deployment_are_coalesced_into_the_latest_one(_app: Application) -> laravel::Result<()> {
    let f = live_service("coalesce", ServiceKind::App).await?;
    let queue = queue::fake();
    let push = async |id: &str, commit: &str| {
        app::actions::deployments::push(&f.user, &f.service, Some(id), Some(commit)).await
    };

    let mut first = push("d1", "aaa").await?.expect("nothing was running");
    assert!(push("d2", "bbb").await?.is_none());
    assert!(push("d3", "ccc").await?.is_none());
    assert!(start_pending(f.service.id).await?.is_none(), "one is still active");
    queue.assert_pushed_times::<DeployService>(1);

    update!(first {
        status: DeploymentStatus::Succeeded
    })
    .await?;
    let next = start_pending(f.service.id).await?.expect("the held push");

    assert_eq!(next.commit_sha.as_deref(), Some("ccc"));
    assert_eq!(next.request_id.as_deref(), Some("d3"));
    queue.assert_pushed_times::<DeployService>(2);
    let service = Service::query().find_or_fail(f.service.id).await?;
    assert!(service.pending_deploy_at.is_none());
    Ok(())
}

#[laravel::test]
async fn a_release_that_fails_to_start_leaves_the_old_container_serving(_app: Application) -> laravel::Result<()> {
    let f = live_service("broken", ServiceKind::App).await?;
    let deployment = queued(f.service.id).await?;
    let mut held = Service::query().find_or_fail(f.service.id).await?;
    update!(held {
        pending_deploy_at: Some(laravel::now()),
        pending_deploy_commit: Some("next"),
    })
    .await?;
    let _queue = queue::fake();

    let commands = run(&f, deployment.id, |payload| container_host(payload, "exited|0|")).await?;

    assert!(position(&commands, "openoxide-svc-1-candidate").is_some());
    assert!(position(&commands, r#""container","stop""#).is_none());
    assert!(position(&commands, r#""container","rename""#).is_none());
    let deployment = Deployment::query().find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);
    let service = Service::query().find_or_fail(f.service.id).await?;
    assert_eq!(service.status, ServiceStatus::Running);
    let next = Deployment::query()
        .filter(Deployment::service_id.eq(service.id) & Deployment::status.eq(DeploymentStatus::Queued))
        .first()
        .await?;
    assert_eq!(next.and_then(|next| next.commit_sha).as_deref(), Some("next"));
    Ok(())
}

#[laravel::test]
async fn a_healthy_release_is_proven_before_the_old_container_stops(_app: Application) -> laravel::Result<()> {
    let f = live_service("healthy", ServiceKind::App).await?;
    let deployment = queued(f.service.id).await?;

    let commands = run(&f, deployment.id, |payload| {
        container_host(payload, "running|0|healthy")
    })
    .await?;

    let proven = position(&commands, r#""--name","openoxide-svc-1-candidate""#).expect("a trial run");
    let stopped = position(&commands, r#""container","stop""#).expect("the old one is replaced");
    assert!(proven < stopped);
    assert!(!commands[proven].contains("--publish"));
    let deployment = Deployment::query().find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded);
    Ok(())
}

#[laravel::test]
async fn a_service_with_a_volume_is_stopped_first_and_restored(_app: Application) -> laravel::Result<()> {
    let f = live_service("stateful", ServiceKind::App).await?;
    create!(ServiceMount {
        service_id: f.service.id,
        mount_type: "volume",
        source: "data",
        target: "/data",
    })
    .await?;
    let deployment = queued(f.service.id).await?;
    let mut set_aside = false;

    let commands = run(&f, deployment.id, |payload| {
        set_aside |= payload.contains(r#""container","rename""#);
        if set_aside && payload.contains("-previous$") {
            return (0, "openoxide-svc-1-previous".into());
        }
        container_host(payload, "exited|0|")
    })
    .await?;

    assert!(position(&commands, "-candidate").is_none());
    assert!(position(&commands, r#""rename","openoxide-svc-1-previous","openoxide-svc-1""#).is_some());
    let service = Service::query().find_or_fail(f.service.id).await?;
    assert_eq!(service.status, ServiceStatus::Running);
    Ok(())
}

#[laravel::test]
async fn an_unhealthy_compose_release_is_replaced_by_the_previous_file(_app: Application) -> laravel::Result<()> {
    let f = live_service("compose", ServiceKind::Compose).await?;
    let deployment = queued(f.service.id).await?;
    let mut ups = 0;

    let commands = run(&f, deployment.id, |payload| {
        if payload.contains(r#""up","#) {
            ups += 1;
        }
        if payload.contains(r#""compose""#) && payload.contains(r#""ps""#) && payload.contains("json") {
            let state = if ups == 1 { "exited" } else { "running" };
            let exit = if ups == 1 { 1 } else { 0 };
            return (
                0,
                format!(r#"{{"Service":"web","Name":"1-web-1","State":"{state}","ExitCode":{exit}}}"#),
            );
        }
        if payload.contains("traefik:v3") && payload.contains("docker-compose.yml") {
            return (0, "services:\n  web:\n    image: nginx:previous\n".into());
        }
        (0, String::new())
    })
    .await?;

    assert!(position(&commands, "nginx:previous").is_some(), "{commands:#?}");
    assert_eq!(commands.iter().filter(|c| c.contains(r#""up","#)).count(), 2);
    let deployment = Deployment::query().find_or_fail(deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert!(deployment.logs().await.contains("the previous version was restored"));
    let service = Service::query().find_or_fail(f.service.id).await?;
    assert_eq!(service.status, ServiceStatus::Running);
    Ok(())
}

#[test]
fn compose_containers_are_up_only_when_none_is_broken_or_starting() {
    let container = |state: &str, health: &str, exit_code: i64| ComposeContainer {
        service: "web".into(),
        state: state.into(),
        health: health.into(),
        exit_code,
        ..ComposeContainer::default()
    };
    let job = container("exited", "", 0);

    assert_eq!(
        compose_state(&[container("running", "healthy", 0), job]),
        ComposeState::Up
    );
    assert_eq!(
        compose_state(&[container("running", "starting", 0)]),
        ComposeState::Starting
    );
    assert_eq!(compose_state(&[container("created", "", 0)]), ComposeState::Starting);
    for broken in [
        container("exited", "", 1),
        container("restarting", "", 0),
        container("running", "unhealthy", 0),
    ] {
        assert!(matches!(compose_state(&[broken]), ComposeState::Failed(_)));
    }
}
