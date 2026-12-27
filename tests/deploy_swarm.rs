//! Swarm deployments driven through a faked agent: the commands issued, how convergence is read, and
//! that a Swarm service never touches the standalone container path.

use std::sync::Mutex;

use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Deployment, DeploymentStatus, Project, Server,
    ServerStatus, ServerTransport, Service, ServiceKind, ServiceMount, User,
};
use app::services::deploy::replica_lines;
use app::services::deploy::swarm::distribute::{Distribution, decide, digest_for, spreads_across_nodes};
use app::services::deploy::swarm::settings::{ModeSettings, SwarmSettings};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Fixture {
    user: User,
    service: Service,
    server: Server,
    deployment: Deployment,
}

async fn fixture(tag: &str, kind: ServiceKind) -> laravel::Result<Fixture> {
    let user = create!(User {
        name: "Swarmer",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "manager-1",
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some("node1"),
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "swarm-project",
        slug: format!("swarm-{tag}"),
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
        source_type: Some("DOCKER"),
        deploy_mode: DeployMode::Swarm,
        replicas: 2,
    })
    .await?;
    let deployment = create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Queued,
    })
    .await?;

    Ok(Fixture {
        user,
        service,
        server,
        deployment,
    })
}

/// How the fake cluster answers `service inspect` once the stack has been deployed.
#[derive(Clone, Copy)]
enum Outcome {
    Converges,
    RollsBack,
}

fn engine(outcome: Outcome, state: &Mutex<bool>) -> impl Fn(&str) -> (i32, String) + '_ {
    move |payload: &str| {
        let has = |needle: &str| payload.contains(needle);
        let mut deployed = state.lock().unwrap();
        if has(r#""stack""#) && has(r#""deploy""#) {
            *deployed = true;
            return (0, "Creating service openoxide-svc_app".into());
        }
        if has(r#""info""#) || (has(r#""swarm""#) && has(r#""inspect""#)) {
            let info = json!({
                "LocalNodeState": "active", "ControlAvailable": true, "NodeID": "node1",
                "NodeAddr": "10.0.0.9", "Nodes": 1, "Managers": 1,
                "Cluster": { "ID": "cluster1" },
            });
            return (0, info.to_string());
        }
        if has(r#""network""#) && has(r#""inspect""#) {
            return (
                0,
                json!([{ "Id": "n1", "Name": "x", "Driver": "overlay", "Scope": "swarm" }]).to_string(),
            );
        }
        if has(r#""node""#) && has(r#""inspect""#) {
            return (
                0,
                json!([{
                    "ID": "node1",
                    "Spec": { "Role": "manager", "Availability": "active" },
                    "Description": { "Hostname": "manager-1" },
                    "Status": { "State": "ready", "Addr": "10.0.0.9" },
                }])
                .to_string(),
            );
        }
        if has(r#""node""#) && has(r#""ls""#) {
            return (0, json!({ "ID": "node1" }).to_string());
        }
        if has(r#""service""#) && has(r#""inspect""#) {
            if !*deployed {
                return (1, "Status: Error: no such service".into());
            }
            let status = match outcome {
                Outcome::Converges => json!({ "State": "completed", "StartedAt": "t0", "Message": "update completed" }),
                Outcome::RollsBack => {
                    json!({ "State": "rollback_completed", "StartedAt": "t0", "Message": "rollback completed" })
                }
            };
            let service = json!([{
                "ID": "svc1", "Version": { "Index": 5 },
                "PreviousSpec": { "Name": "s" },
                "Spec": { "Name": "s", "Mode": { "Replicated": { "Replicas": 2 } }, "TaskTemplate": {
                    "ForceUpdate": 0,
                    "ContainerSpec": { "Image": format!("nginx:1.27@{DIGEST}") },
                } },
                "UpdateStatus": status,
            }]);
            return (0, service.to_string());
        }
        if has(r#""service""#) && has(r#""ps""#) {
            let task = |id: &str, state: &str, error: &str| {
                json!({ "ID": id, "Name": format!("s_app.{id}"), "Image": "nginx", "Node": "manager-1",
                    "DesiredState": "Running", "CurrentState": state, "Error": error, "Ports": "" })
                .to_string()
            };
            let rows = match outcome {
                Outcome::Converges => [
                    task("1", "Running 2 seconds ago", ""),
                    task("2", "Running 2 seconds ago", ""),
                ],
                Outcome::RollsBack => [
                    task("1", "Running 2 seconds ago", ""),
                    task("2", "Failed 1 second ago", "task: non-zero exit (1)"),
                ],
            };
            return (0, rows.join("\n"));
        }
        (0, String::new())
    }
}

/// Answers the agent commands of one request.
async fn while_answering<T>(
    f: &Fixture,
    outcome: Outcome,
    request: impl Future<Output = T>,
) -> laravel::Result<(T, Vec<String>)> {
    let state = Mutex::new(true);
    let reply = engine(outcome, &state);
    let answering = async {
        loop {
            answer_pending(f, &reply).await?;
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    };
    let answered = tokio::select! {
        answered = request => answered,
        failed = answering => return failed,
    };
    Ok((answered, payloads(f).await?))
}

async fn answer_pending(f: &Fixture, reply: &impl Fn(&str) -> (i32, String)) -> laravel::Result<()> {
    let pending = AgentCommand::query()
        .filter(AgentCommand::server_id.eq(f.server.id))
        .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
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
    Ok(())
}

async fn payloads(f: &Fixture) -> laravel::Result<Vec<String>> {
    Ok(AgentCommand::query()
        .filter(AgentCommand::server_id.eq(f.server.id))
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect())
}

async fn run(f: &Fixture, outcome: Outcome) -> laravel::Result<Vec<String>> {
    let state = Mutex::new(false);
    let reply = engine(outcome, &state);
    let job = DeployService {
        deployment_id: f.deployment.id,
    };
    let answering = async {
        loop {
            answer_pending(f, &reply).await?;
            let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
            if matches!(
                deployment.status,
                DeploymentStatus::Succeeded | DeploymentStatus::Failed
            ) {
                return Ok::<(), laravel::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    };
    let (result, answered) = tokio::join!(job.handle(), answering);
    result?;
    answered?;

    payloads(f).await
}

fn used(commands: &[String], needles: &[&str]) -> bool {
    commands
        .iter()
        .any(|command| needles.iter().all(|needle| command.contains(needle)))
}

#[laravel::test]
async fn a_swarm_image_service_deploys_one_stack_and_waits_for_the_update_to_converge(
    _app: Application,
) -> laravel::Result<()> {
    let f = fixture("converges", ServiceKind::App).await?;
    let commands = run(&f, Outcome::Converges).await?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    assert!(logs.contains("converged (completed)"), "{logs}");
    assert!(logs.contains("Convergence"), "{logs}");

    assert!(used(
        &commands,
        &[
            r#""stack""#,
            r#""deploy""#,
            "--prune",
            "--with-registry-auth",
            "stack.yml"
        ]
    ));
    assert!(
        used(&commands, &["openoxide-swarm"]),
        "the overlay networks are ensured"
    );
    // None of the standalone rollout ran: no rename of an old container, no `run --name openoxide-svc-N`.
    assert!(!used(&commands, &[r#""rename""#]), "{commands:#?}");
    assert!(
        !used(&commands, &[r#""run""#, r#""--name""#, "openoxide-svc-"]),
        "{commands:#?}"
    );
    // The stack file is written through the typed file builder with 0600 permissions.
    assert!(used(&commands, &["install", "0600", "stack.yml"]), "{commands:#?}");

    assert_eq!(
        deployment.image_ref.as_deref(),
        Some(format!("nginx:1.27@{DIGEST}").as_str())
    );
    assert_eq!(deployment.swarm_update_state.as_deref(), Some("completed"));
    assert!(deployment.rollbackable);
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.swarm_image_digest.as_deref(), Some(DIGEST));
    assert_eq!(service.swarm_last_update_state.as_deref(), Some("completed"));
    Ok(())
}

#[laravel::test]
async fn a_rolled_back_update_fails_the_deployment_with_the_task_error(_app: Application) -> laravel::Result<()> {
    let f = fixture("rolls-back", ServiceKind::App).await?;
    let commands = run(&f, Outcome::RollsBack).await?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Failed, "{logs}");
    assert!(logs.contains("Swarm service update rolled back"), "{logs}");
    assert!(logs.contains("non-zero exit (1)"), "{logs}");
    assert!(!used(&commands, &[r#""rename""#]));
    assert!(!deployment.rollbackable);
    Ok(())
}

#[laravel::test]
async fn a_worker_is_never_sent_cluster_commands(_app: Application) -> laravel::Result<()> {
    let f = fixture("worker", ServiceKind::App).await?;
    let mut server = Server::find_or_fail(f.server.id).await?;
    update!(server {
        swarm_role: Some("worker"),
        swarm_manager_server_id: None::<u64>,
    })
    .await?;
    let state = Mutex::new(false);
    let _ = engine(Outcome::Converges, &state);

    DeployService {
        deployment_id: f.deployment.id,
    }
    .handle()
    .await?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Failed);
    assert!(deployment.logs().await.contains("Swarm worker"));
    let sent = AgentCommand::query()
        .filter(AgentCommand::server_id.eq(f.server.id))
        .get()
        .await?;
    assert!(sent.is_empty(), "nothing is sent to a worker: {sent:#?}");
    Ok(())
}

fn replicated(count: u64) -> SwarmSettings {
    SwarmSettings {
        mode: Some(ModeSettings::replicated(count)),
        ..SwarmSettings::default()
    }
}

#[test]
fn images_built_here_need_a_registry_unless_they_stay_on_one_node() {
    let registry = Some("registry.example.com/team/app:7");
    assert_eq!(
        decide(&replicated(3), 3, true, registry, false),
        Ok(Distribution::Push {
            target: "registry.example.com/team/app:7".into()
        })
    );
    let blocked = decide(&replicated(3), 3, true, None, false).unwrap_err();
    assert!(blocked.contains("registry"), "{blocked}");
    let global = SwarmSettings {
        mode: Some(ModeSettings::global()),
        ..SwarmSettings::default()
    };
    assert!(decide(&global, 1, true, None, false).is_err());
    assert_eq!(
        decide(&replicated(1), 1, true, None, false),
        Ok(Distribution::PinToBuildNode)
    );
    // Pulled images need nothing, whatever the spread.
    assert_eq!(decide(&replicated(9), 9, false, None, false), Ok(Distribution::Pulled));
    assert!(spreads_across_nodes(&replicated(2), 1));
    assert!(!spreads_across_nodes(&SwarmSettings::default(), 1));
}

#[test]
fn registry_digests_are_matched_by_repository() {
    let digests = vec![
        format!("other.example.com/app@{DIGEST}"),
        format!("registry.example.com:5000/team/app@{DIGEST}"),
    ];
    assert_eq!(
        digest_for(&digests, "registry.example.com:5000/team/app:12").as_deref(),
        Some(DIGEST)
    );
    assert_eq!(digest_for(&digests, "registry.example.com/missing:1"), None);
}

#[test]
fn service_logs_are_narrowed_to_one_replica_by_slot_or_task_id() {
    let logs = "svc_app.1.abc123 | one\nsvc_app.2.def456 | two\nsvc_app.1.abc123 | three\nunprefixed\n";
    assert_eq!(
        replica_lines(logs, "1"),
        "svc_app.1.abc123 | one\nsvc_app.1.abc123 | three\n"
    );
    assert_eq!(replica_lines(logs, "def"), "svc_app.2.def456 | two\n");
    assert_eq!(replica_lines(logs, ""), logs);
}

#[laravel::test]
async fn a_source_built_image_on_several_replicas_is_refused_before_anything_is_built(
    _app: Application,
) -> laravel::Result<()> {
    let f = fixture("no-registry", ServiceKind::App).await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        source_type: Some("GIT"),
        repo_url: Some("https://github.com/example/app.git"),
        image: None::<String>,
        replicas: 3,
    })
    .await?;
    let commands = run(&f, Outcome::Converges).await?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Failed, "{logs}");
    assert!(logs.contains("Select a registry"), "{logs}");
    assert!(
        !used(&commands, &["git"]) && !used(&commands, &[r#""build""#]),
        "{commands:#?}"
    );
    assert!(!used(&commands, &[r#""stack""#, r#""deploy""#]));
    Ok(())
}

#[laravel::test]
async fn a_database_is_pinned_to_the_node_its_first_deploy_put_its_data_on(_app: Application) -> laravel::Result<()> {
    let f = fixture("pinned", ServiceKind::Database).await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        source_type: None::<String>,
        image: Some("redis:7"),
        db_kind: Some("REDIS"),
        replicas: 1,
    })
    .await?;
    run(&f, Outcome::Converges).await?;

    let logs = Deployment::find_or_fail(f.deployment.id).await?.logs().await;
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.swarm_last_update_state.as_deref(), Some("completed"), "{logs}");
    assert_eq!(service.swarm().unwrap().pinned_node.as_deref(), Some("manager-1"));
    assert_eq!(service.replicas, 1);
    Ok(())
}

#[laravel::test]
async fn a_service_placed_by_its_own_constraints_is_not_pinned(_app: Application) -> laravel::Result<()> {
    let f = fixture("constrained", ServiceKind::App).await?;
    create!(ServiceMount {
        service_id: f.service.id,
        mount_type: "volume",
        source: "data",
        target: "/data",
        read_only: false,
    })
    .await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        swarm_settings: Some(json!({ "placement": { "Constraints": ["node.hostname==worker-1"] } }).to_string()),
    })
    .await?;
    run(&f, Outcome::Converges).await?;

    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.swarm_last_update_state.as_deref(), Some("completed"));
    assert_eq!(service.swarm().unwrap().pinned_node, None);
    Ok(())
}

#[laravel::test]
async fn scaling_and_rolling_back_leave_the_service_with_the_count_docker_runs(
    app: Application,
) -> laravel::Result<()> {
    let f = fixture("replicas", ServiceKind::App).await?;
    let mut deployment = Deployment::find_or_fail(f.deployment.id).await?;
    update!(deployment {
        status: DeploymentStatus::Succeeded
    })
    .await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service { replicas: 5 }).await?;
    let url = format!("/services/{}", service.id);

    let rollback = async {
        app.post(format!("{url}/swarm/rollbacks"))
            .acting_as(&f.user)
            .json(json!({}))
            .await
    };
    let (rolled_back, _) = while_answering(&f, Outcome::RollsBack, rollback).await?;
    rolled_back.assert_ok();
    // The fake cluster's spec holds two replicas.
    assert_eq!(Service::find_or_fail(service.id).await?.replicas, 2);

    update!(service { replicas: 1 }).await?;
    let scale = async {
        app.post(format!("{url}/scalings"))
            .acting_as(&f.user)
            .json(json!({ "replicas": 2 }))
            .await
    };
    let (scaled, commands) = while_answering(&f, Outcome::Converges, scale).await?;
    scaled.assert_ok();
    assert!(used(&commands, &["scale", "_app=2"]), "{commands:#?}");
    let service = Service::find_or_fail(service.id).await?;
    assert_eq!(service.replicas, 2);
    assert_eq!(service.desired_replicas(), 2);
    Ok(())
}

/// Another manager of the fixture's cluster.
async fn manager(f: &Fixture, name: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: f.user.id,
        name: name,
        host: "10.0.0.11",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        status: ServerStatus::Online,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some(name),
        swarm_cluster_id: Some("cluster1"),
    })
    .await?;
    let id = server.id;
    update!(server {
        swarm_manager_server_id: Some(id),
    })
    .await?;
    Ok(server)
}

#[laravel::test]
async fn a_rollout_is_watched_through_another_manager_when_the_first_one_drops(
    _app: Application,
) -> laravel::Result<()> {
    let mut f = fixture("failover", ServiceKind::App).await?;
    update!(f.server {
        status: ServerStatus::Online,
        swarm_cluster_id: Some("cluster1"),
    })
    .await?;
    let second = manager(&f, "manager-2").await?;
    manager(&f, "manager-3").await?;
    let mut worker = manager(&f, "worker-1").await?;
    let first_id = f.server.id;
    update!(worker {
        swarm_role: Some("worker"),
        swarm_manager_server_id: Some(first_id),
    })
    .await?;

    let state = Mutex::new(false);
    let reply = engine(Outcome::Converges, &state);
    let job = DeployService {
        deployment_id: f.deployment.id,
    };
    let answering = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                // The first manager's daemon goes away as soon as it has taken the stack.
                let dropped = command.server_id == f.server.id
                    && *state.lock().unwrap()
                    && !command.payload.contains(r#""deploy""#);
                let (exit_code, output) = if dropped {
                    (1, "Cannot connect to the Docker daemon".to_string())
                } else {
                    reply(&command.payload)
                };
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
            let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
            if matches!(
                deployment.status,
                DeploymentStatus::Succeeded | DeploymentStatus::Failed
            ) {
                return Ok::<(), laravel::Error>(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    };
    let (result, answered) = tokio::join!(job.handle(), answering);
    result?;
    answered?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded);
    let commands = AgentCommand::query().get().await?;
    let deploys: Vec<_> = commands
        .iter()
        .filter(|command| command.payload.contains(r#""stack""#) && command.payload.contains(r#""deploy""#))
        .collect();
    assert_eq!(deploys.len(), 1);
    assert_eq!(deploys[0].server_id, f.server.id);
    assert!(commands.iter().any(|command| command.server_id == second.id
        && command.payload.contains(r#""service""#)
        && command.payload.contains(r#""inspect""#)));
    assert_eq!(
        Server::find_or_fail(worker.id).await?.swarm_manager_server_id,
        Some(second.id)
    );
    Ok(())
}

#[laravel::test]
async fn only_variables_asked_for_as_files_become_docker_secrets(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("secrets", ServiceKind::App).await?;
    update!(f.service {
        env_vars_encrypted: Some("API_KEY=hunter2\nAPI_KEY_FILE=/run/secrets/API_KEY\nPLAIN_TOKEN=visible\nOTHER=kept\nOTHER_FILE=/etc/other"),
    })
    .await?;
    let commands = run(&f, Outcome::Converges).await?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    assert!(
        used(&commands, &[r#""secret""#, r#""create""#, "-env-"]),
        "{commands:#?}"
    );
    assert_eq!(
        commands
            .iter()
            .filter(|command| command.contains(r#""secret""#) && command.contains(r#""create""#))
            .count(),
        1,
        "{commands:#?}"
    );

    let snapshot = deployment.compose_snapshot.unwrap_or_default();
    assert!(snapshot.contains("target: API_KEY"), "{snapshot}");
    assert!(!snapshot.contains("API_KEY: "), "{snapshot}");
    assert!(snapshot.contains("API_KEY_FILE: "), "{snapshot}");
    for kept in ["PLAIN_TOKEN: ", "OTHER: "] {
        assert!(snapshot.contains(kept), "{snapshot}");
    }
    assert!(!logs.contains("hunter2"), "{logs}");
    Ok(())
}

#[laravel::test]
async fn a_service_without_file_variables_creates_no_secrets(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("no-secrets", ServiceKind::App).await?;
    update!(f.service {
        env_vars_encrypted: Some("API_KEY=hunter2"),
    })
    .await?;
    let commands = run(&f, Outcome::Converges).await?;

    assert!(!used(&commands, &[r#""secret""#, r#""create""#]), "{commands:#?}");
    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    let snapshot = deployment.compose_snapshot.unwrap_or_default();
    assert!(snapshot.contains("API_KEY: "), "{snapshot}");
    Ok(())
}

#[laravel::test]
async fn custom_networks_are_joined_beside_the_overlay_on_swarm(_app: Application) -> laravel::Result<()> {
    let mut f = fixture("networks", ServiceKind::App).await?;
    update!(f.service {
        custom_networks: Some("cache, backend, cache, openoxide-swarm"),
    })
    .await?;
    run(&f, Outcome::Converges).await?;

    let deployment = Deployment::query().find_or_fail(f.deployment.id).await?;
    let logs = deployment.logs().await;
    assert_eq!(deployment.status, DeploymentStatus::Succeeded, "{logs}");
    let snapshot = deployment.compose_snapshot.unwrap_or_default();
    for network in ["backend", "cache", "openoxide-swarm"] {
        assert!(snapshot.contains(&format!("name: {network}\n")), "{snapshot}");
    }
    Ok(())
}
