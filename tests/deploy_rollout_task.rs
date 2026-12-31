//! The rollout task as a deployment uses it: sent step by step to an agent that cannot take it, and
//! as one task to a linked host. The host test only asks Docker for an image that does not exist.

mod support;

use std::time::Duration;

use agent_proto::rpc::RunScriptRequest;
use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Deployment, DeploymentStatus, Project, Server, ServerTransport,
    Service, ServiceKind, User,
};
use app::services::deploy::host_task_key;
use app::services::log_files::{self, LogKind};
use app::services::server::executor::ServerExecutor;
use app::services::server::host_trace::{self, Transport};
use app::services::server::tasks;
use host_runner::service::HostConfig;
use host_tasks::{HostTask, RegistrySignIn, Secret, SignInRegistry};
use laravel::cache;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{panel_listener, spawn_host, wait_until_live};

async fn service_on(server: &Server) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: server.user_id,
        name: "rollout",
        slug: "rollout",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "svc",
        kind: ServiceKind::App,
        image: Some("nginx:1.27"),
        port: 8080,
    })
    .await?;
    update!(service {
        source_type: Some("DOCKER"),
        env_vars_encrypted: Some("API_KEY=key-s3cret"),
    })
    .await?;
    Ok(service)
}

async fn server() -> laravel::Result<Server> {
    let user = User::factory().create().await?;
    create!(Server {
        user_id: user.id,
        name: "edge",
        host: "192.0.2.31",
        agent_token: Some("s3cret"),
    })
    .await
}

async fn queued(service: &Service) -> laravel::Result<Deployment> {
    create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Queued,
    })
    .await
}

/// A service whose agent is linked to another process, so every command goes through the mailbox.
async fn through_the_mailbox() -> laravel::Result<(Service, Deployment)> {
    let mut server = server().await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    let service = service_on(&server).await?;
    let deployment = queued(&service).await?;
    Ok((service, deployment))
}

/// Answers each queued command until the job ends; `None` leaves a command running.
async fn run_answering(deployment: u64, mut reply: impl FnMut(&str) -> Option<String>) -> laravel::Result<Vec<String>> {
    let agent = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .order_by(AgentCommand::id.asc())
                .get()
                .await?;
            for mut command in pending {
                assert_eq!(command.kind, "exec", "the task and its secrets are never stored");
                let Some(output) = reply(&command.payload) else {
                    continue;
                };
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await?;
                update!(command {
                    status: AgentCommandStatus::Succeeded,
                    exit_code: Some(0),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        #[allow(unreachable_code)]
        laravel::Result::Ok(())
    };
    let job = DeployService {
        deployment_id: deployment,
    };
    tokio::select! {
        ran = job.handle() => ran?,
        stopped = agent => return Err(stopped.expect_err("the agent loop only ends on an error")),
    }
    let commands = AgentCommand::query().order_by(AgentCommand::id.asc()).get().await?;
    Ok(commands
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect())
}

/// The container named `name` exists and nothing else; a new one is healthy.
fn answer(payload: &str, name: &str) -> String {
    if payload.contains("State.Status") {
        "running|0|healthy".into()
    } else if payload.contains(&format!("name=^/{name}$")) {
        name.into()
    } else if payload.contains(r#""logs""#) {
        "connected with key-s3cret".into()
    } else {
        String::new()
    }
}

#[laravel::test]
async fn an_agent_without_the_task_is_sent_the_steps_and_secrets_stay_masked(_app: Application) -> laravel::Result<()> {
    let (service, deployment) = through_the_mailbox().await?;
    let name = format!("openoxide-svc-{}", service.id);

    let before = host_trace::counts().await;
    let commands = run_answering(deployment.id, |payload| Some(answer(payload, &name))).await?;
    let made = host_trace::counts().await.since(before);
    assert_eq!(made.get(Transport::AgentTask), 0);
    assert_eq!(made.get(Transport::Mailbox), commands.len() as u64);
    assert!(commands.len() > 1, "each step is its own call");

    let deployment = Deployment::find_or_fail(deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    assert!(logs.contains("==> Ready:"), "{logs}");
    assert!(logs.contains("connected with ********"), "{logs}");
    assert!(!logs.contains("key-s3cret"), "{logs}");
    let summary = format!("==> Transport: {} mailbox calls", commands.len());
    assert!(logs.contains(&summary), "{logs}");
    assert!(logs.contains("this process holds no agent link"), "{logs}");
    Ok(())
}

#[laravel::test]
async fn cancelling_mid_swap_puts_the_previous_container_back(_app: Application) -> laravel::Result<()> {
    let (service, deployment) = through_the_mailbox().await?;
    let name = format!("openoxide-svc-{}", service.id);
    let previous = format!("{name}-previous");
    let id = deployment.id;
    let (swapped, mut cancel_now) = tokio::sync::mpsc::unbounded_channel();
    let mut cancelled = false;
    let mut set_aside = false;
    let canceller = async {
        cancel_now.recv().await;
        update!(Deployment::query().filter(Deployment::id.eq(id)) {
            status: DeploymentStatus::Cancelled,
        })
        .await?;
        laravel::Result::Ok(())
    };

    let work = run_answering(id, |payload| {
        set_aside |= payload.contains(r#""rename""#) && payload.contains(&previous);
        // The new container, under the live name, never answers until the deployment is cancelled.
        let watched = set_aside && payload.contains("State.Status") && !payload.contains("-candidate");
        if watched && !cancelled {
            cancelled = true;
            let _ = swapped.send(());
            return None;
        }
        if set_aside && payload.contains(&format!("name=^/{previous}$")) {
            return Some(previous.clone());
        }
        Some(answer(payload, &name))
    });
    let (commands, stopped): (_, laravel::Result<()>) = tokio::join!(work, canceller);
    stopped?;
    let commands = commands?;

    let restored = commands.iter().any(|command| {
        let renamed = command.find(&format!("\"{previous}\""));
        command.contains(r#""rename""#) && renamed < command.rfind(&format!("\"{name}\""))
    });
    assert!(restored, "{commands:#?}");
    let logs = Deployment::find_or_fail(id).await?.logs().await;
    assert!(!logs.contains("key-s3cret"), "{logs}");
    Ok(())
}

#[laravel::test]
async fn a_linked_host_runs_the_rollout_as_one_task(_app: Application) -> laravel::Result<()> {
    let server = server().await?;
    let address = panel_listener().await;
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let _power = spawn_host(address, server.id, "edge-1", config).await;
    let server = wait_until_live(server.id).await;
    let service = service_on(&server).await?;
    let mut source = queued(&service).await?;
    update!(source {
        status: DeploymentStatus::Succeeded,
        image_ref: Some("openoxide-test.invalid/absent:0"),
    })
    .await?;
    let rollback = create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Queued,
        rollback_of_id: Some(source.id),
    })
    .await?;

    let before = host_trace::counts().await;
    DeployService {
        deployment_id: rollback.id,
    }
    .handle()
    .await?;
    let made = host_trace::counts().await.since(before);
    assert_eq!(made.get(Transport::AgentTask), 1);
    assert_eq!(made.get(Transport::Mailbox), 0);

    let rollback = Deployment::find_or_fail(rollback.id).await?;
    let logs = rollback.logs().await;
    assert_eq!(rollback.status, DeploymentStatus::Failed, "{logs}");
    assert!(
        logs.contains("==> Rolling back to image openoxide-test.invalid/absent:0"),
        "{logs}"
    );
    assert!(logs.contains("no longer on this server"), "{logs}");
    assert!(logs.contains("==> Transport: 1 host task"), "{logs}");
    assert!(
        AgentCommand::query().get().await?.is_empty(),
        "nothing is stored for the host"
    );
    Ok(())
}

/// The link can go between the check and the hand-over.
#[laravel::test]
async fn a_task_with_secrets_is_not_left_in_the_mailbox_when_the_link_is_gone(
    _app: Application,
) -> laravel::Result<()> {
    let (service, _) = through_the_mailbox().await?;
    let server = Server::query().find_or_fail(service.server_id.unwrap()).await?;
    let link = ServerExecutor::new(&server).map_err(laravel::Error::msg)?;
    let task = HostTask::from(SignInRegistry {
        registry: RegistrySignIn {
            host: "registry.example.com".into(),
            username: "bot".into(),
            password: Secret::new("registry-s3cret"),
        },
    });

    let ran = tasks::on_link(&link, &task, "lost".into(), &mut |_| {}).await;

    assert_eq!(ran, Ok(None), "the caller runs it itself");
    assert!(AgentCommand::query().get().await?.is_empty());
    Ok(())
}

/// A worker that died mid-rollout leaves its task running, and that task removes containers by name.
#[laravel::test]
async fn a_new_deployment_stops_the_task_a_dead_worker_left_running(_app: Application) -> laravel::Result<()> {
    let server = server().await?;
    let address = panel_listener().await;
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let _power = spawn_host(address, server.id, "edge-1", config).await;
    let server = wait_until_live(server.id).await;
    let service = service_on(&server).await?;
    let mut source = queued(&service).await?;
    update!(source {
        status: DeploymentStatus::Succeeded,
        image_ref: Some("openoxide-test.invalid/absent:0"),
    })
    .await?;
    let rollback = create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Queued,
        rollback_of_id: Some(source.id),
    })
    .await?;

    let link = ServerExecutor::new(&server).map_err(laravel::Error::msg)?;
    let client = link.agent_client().await.expect("the host is linked");
    let mut orphan = client
        .run_script(RunScriptRequest {
            script: "sleep 120".into(),
            timeout_seconds: 120,
            command_id: "orphan".into(),
            detach: true,
            stdin: Vec::new(),
        })
        .await
        .expect("the host runs the script");
    let key = host_task_key(service.id, server.id);
    cache::put(&key, "orphan", Duration::from_secs(60)).await?;

    DeployService {
        deployment_id: rollback.id,
    }
    .handle()
    .await?;

    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while orphan.message().await.is_ok_and(|frame| frame.is_some()) {}
    })
    .await;
    assert!(ended.is_ok(), "the orphaned task is still running");
    let logs = Deployment::find_or_fail(rollback.id).await?.logs().await;
    assert!(
        logs.contains("Stopped the task an interrupted deployment left"),
        "{logs}"
    );
    assert_eq!(cache::get::<String>(&key).await?, None);
    Ok(())
}

#[laravel::test]
async fn recovery_cancels_the_task_of_a_deployment_that_lost_its_worker(_app: Application) -> laravel::Result<()> {
    let server = server().await?;
    let address = panel_listener().await;
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let _power = spawn_host(address, server.id, "edge-1", config).await;
    let server = wait_until_live(server.id).await;
    let service = service_on(&server).await?;
    let lost = queued(&service).await?;
    update!(Deployment::query().filter(Deployment::id.eq(lost.id)) {
        status: DeploymentStatus::Running,
        started_at: Some(laravel::now() - 3600.seconds()),
        updated_at: laravel::now() - 3600.seconds(),
    })
    .await?;

    let link = ServerExecutor::new(&server).map_err(laravel::Error::msg)?;
    let client = link.agent_client().await.expect("the host is linked");
    let mut orphan = client
        .run_script(RunScriptRequest {
            script: "sleep 120".into(),
            timeout_seconds: 120,
            command_id: "lost".into(),
            detach: true,
            stdin: Vec::new(),
        })
        .await
        .expect("the host runs the script");
    let key = host_task_key(service.id, server.id);
    cache::put(&key, "lost", Duration::from_secs(60)).await?;

    app::actions::recovery::recover_stale().await?;

    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        while orphan.message().await.is_ok_and(|frame| frame.is_some()) {}
    })
    .await;
    assert!(ended.is_ok(), "the orphaned task is still running");
    assert_eq!(cache::get::<String>(&key).await?, None);
    Ok(())
}
