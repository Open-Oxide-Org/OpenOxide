//! Compose stacks on a cluster: run from the manager, placed on the chosen node, and only reported
//! as deployed once their services converged.

use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Deployment, DeploymentStatus, Project, Registry, Server,
    ServerStatus, ServerTransport, Service, ServiceKind, User,
};
use app::services::deploy::{restart_stack, stack_build};
use app::services::log_files::{self, LogKind};
use app::services::server::executor::ServerExecutor;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

const COMPOSE: &str = r#"version: "3.8"
services:
  web:
    image: nginx:1.27
  db:
    image: redis:7
    deploy:
      placement:
        constraints:
          - node.labels.disk == ssd
"#;

/// How the fake cluster answers for the stack's two services.
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Converges,
    /// Every `web` task is rejected.
    Broken,
    RollsBack,
    /// `web` is a one-off job that exits successfully.
    Completes,
    Drained,
    /// The services cannot be inspected before the deploy.
    Unreadable,
}

struct Fixture {
    manager: Server,
    worker: Server,
    service: Service,
}

fn reply(outcome: Outcome, deployed: bool, payload: &str) -> (i32, String) {
    let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
    if has(&["info"]) {
        let info = json!({ "LocalNodeState": "active", "ControlAvailable": true, "NodeID": "node-m1" });
        return (0, info.to_string());
    }
    if has(&["node", "ls"]) {
        let rows = [
            json!({ "ID": "node-m1" }).to_string(),
            json!({ "ID": "node-w1" }).to_string(),
        ];
        return (0, rows.join("\n"));
    }
    if has(&["node", "inspect"]) {
        let node = |id: &str, role: &str, availability: &str| {
            json!({
                "ID": id,
                "Spec": { "Role": role, "Availability": availability },
                "Description": { "Hostname": format!("host-{id}") },
                "Status": { "State": "ready" },
            })
        };
        let worker = if outcome == Outcome::Drained { "drain" } else { "active" };
        let nodes = json!([node("node-m1", "manager", "active"), node("node-w1", "worker", worker)]);
        return (0, nodes.to_string());
    }
    if has(&["stack", "services"]) {
        return (0, "7_web\n7_db".into());
    }
    let web = payload.contains("7_web");
    if has(&["service", "inspect"]) {
        if outcome == Outcome::Unreadable {
            return (1, "permission denied".into());
        }
        let condition = if web && outcome == Outcome::Completes {
            "none"
        } else {
            "any"
        };
        let mut service = json!({
            "Version": { "Index": 5 },
            "Spec": { "Mode": { "Replicated": { "Replicas": 1 } }, "TaskTemplate": {
                "ForceUpdate": 0, "RestartPolicy": { "Condition": condition },
            } },
        });
        if web && deployed && outcome == Outcome::RollsBack {
            service["UpdateStatus"] =
                json!({ "State": "rollback_completed", "StartedAt": "t1", "Message": "rollback completed" });
        }
        // The first look, before the deploy, must not already carry this rollout.
        return (0, json!([service]).to_string());
    }
    if has(&["service", "ps"]) {
        let task = |id: String, desired: &str, state: &str, error: &str| {
            json!({ "ID": id, "Name": "7_web.1", "Image": "x", "Node": "host-node-w1",
                "DesiredState": desired, "CurrentState": state, "Error": error, "Ports": "" })
            .to_string()
        };
        let rows = match outcome {
            Outcome::Broken if web && deployed => (0..5)
                .map(|n| {
                    task(
                        format!("t{n}"),
                        "Shutdown",
                        "Rejected 1 second ago",
                        "No such image: nginx:nope",
                    )
                })
                .collect(),
            Outcome::Completes if web => vec![task("job".into(), "Shutdown", "Complete 1 second ago", "")],
            _ => vec![task("ok".into(), "Running", "Running 2 seconds ago", "")],
        };
        return (0, rows.join("\n"));
    }
    (0, String::new())
}

async fn member(owner: &User, name: &str, role: &str, node_id: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        status: ServerStatus::Online,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
        swarm_state: Some("active"),
        swarm_role: Some(role),
        swarm_node_id: Some(node_id),
        swarm_cluster_id: Some("c1"),
    })
    .await?;
    Ok(server)
}

/// A compose stack on `worker-1`, whose cluster is managed by `manager-1`.
async fn fixture() -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Stacker",
        email: "swarm-stack@example.com",
        password: "password123",
    })
    .await?;
    let manager = member(&owner, "manager-1", "manager", "node-m1").await?;
    let mut worker = member(&owner, "worker-1", "worker", "node-w1").await?;
    update!(worker {
        swarm_manager_server_id: Some(manager.id),
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "shop",
        slug: "swarm-stack",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(worker.id),
        name: "stack",
        kind: ServiceKind::Compose,
        port: 8080,
    })
    .await?;
    update!(service {
        compose_type: Some("stack"),
        source_type: Some("RAW"),
        compose_yaml: Some(COMPOSE),
    })
    .await?;
    Ok(Fixture {
        manager,
        worker,
        service,
    })
}

struct Deployed {
    record: Deployment,
    log: String,
    control: Vec<String>,
    target: Vec<String>,
}

async fn deploy(f: &Fixture, outcome: Outcome) -> laravel::Result<Deployed> {
    AgentCommand::query().delete().await?;
    let queued = create!(Deployment {
        service_id: f.service.id,
        status: DeploymentStatus::Queued,
    })
    .await?;
    let job = DeployService {
        deployment_id: queued.id,
    };
    let answers = answer(outcome);
    tokio::select! {
        result = job.handle() => result?,
        stopped = answers => stopped?,
    }
    let record = Deployment::find_or_fail(queued.id).await?;
    Ok(Deployed {
        log: record.logs().await,
        record,
        control: sent_to(&f.manager).await?,
        target: sent_to(&f.worker).await?,
    })
}

/// Plays the agents until the work being tested is done.
async fn answer(outcome: Outcome) -> laravel::Result<()> {
    let mut deployed = false;
    loop {
        let pending = AgentCommand::query()
            .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
            .get()
            .await?;
        for mut command in pending {
            deployed |= command.payload.contains(r#""deploy""#);
            let (code, output) = reply(outcome, deployed, &command.payload);
            let log_path = LogKind::AgentCommand.path(command.id);
            log_files::write(&log_path, &output).await?;
            update!(command {
                status: if code == 0 {
                    AgentCommandStatus::Succeeded
                } else {
                    AgentCommandStatus::Failed
                },
                exit_code: Some(code),
                log_path: Some(log_path.as_str()),
                finished_at: Some(laravel::now()),
            })
            .await?;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

async fn sent_to(server: &Server) -> laravel::Result<Vec<String>> {
    Ok(AgentCommand::query()
        .filter(AgentCommand::server_id.eq(server.id))
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .collect())
}

fn used(commands: &[String], needles: &[&str]) -> bool {
    commands
        .iter()
        .any(|command| needles.iter().all(|needle| command.contains(needle)))
}

#[laravel::test]
async fn a_stack_on_a_worker_is_deployed_and_watched_from_the_manager(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let done = deploy(&f, Outcome::Converges).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    // The worker is the ingress, so only its route file is looked at.
    assert!(
        done.target.iter().all(|command| command.contains("traefik/dynamic")),
        "{:#?}",
        done.target
    );
    assert!(used(
        &done.control,
        &[
            r#""stack""#,
            r#""deploy""#,
            "docker-compose.yml",
            "openoxide-placement.yml"
        ]
    ));
    assert!(used(&done.control, &["openoxide-placement.yml", "node.id == node-w1"]));
    // `db` placed itself, so only `web` is added.
    assert!(done.log.contains("Placing web on the target node"), "{}", done.log);
    assert!(done.log.contains("every service converged"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn a_stack_on_a_manager_keeps_its_own_placement(_app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    update!(f.service {
        server_id: Some(f.manager.id),
    })
    .await?;
    let done = deploy(&f, Outcome::Converges).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);
    assert!(
        !used(&done.control, &["openoxide-placement.yml"]),
        "{:#?}",
        done.control
    );
    Ok(())
}

#[laravel::test]
async fn a_stack_whose_tasks_do_not_start_is_reported_failed(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    for (outcome, reason) in [
        (Outcome::Broken, "No such image: nginx:nope"),
        (Outcome::RollsBack, "rolled back"),
    ] {
        let done = deploy(&f, outcome).await?;
        assert_eq!(done.record.status, DeploymentStatus::Failed, "{}", done.log);
        assert!(done.log.contains("7_web: "), "{}", done.log);
        assert!(done.log.contains(reason), "expected `{reason}`: {}", done.log);
    }
    Ok(())
}

#[laravel::test]
async fn a_stack_whose_current_state_cannot_be_read_is_not_deployed(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let done = deploy(&f, Outcome::Unreadable).await?;
    assert_eq!(done.record.status, DeploymentStatus::Failed, "{}", done.log);
    assert!(
        done.log.contains("Could not read the stack's current state"),
        "{}",
        done.log
    );
    assert!(
        !used(&done.control, &[r#""stack""#, r#""deploy""#]),
        "{:#?}",
        done.control
    );
    Ok(())
}

#[laravel::test]
async fn a_one_off_job_that_completed_counts_as_converged(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let done = deploy(&f, Outcome::Completes).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn a_drained_target_is_refused_before_the_stack_is_written(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let done = deploy(&f, Outcome::Drained).await?;
    assert_eq!(done.record.status, DeploymentStatus::Failed, "{}", done.log);
    assert!(done.log.contains("worker-1 is drained"), "{}", done.log);
    for word in [r#""deploy""#, r#""mkdir""#, r#""install""#] {
        assert!(!used(&done.control, &[word]), "{word}: {:#?}", done.control);
    }
    Ok(())
}

const BUILT: &str = r#"version: "3.8"
services:
  My_Web:
    build: ./web
    image: shop/web
  worker:
    image: shop/web
  db:
    image: redis:7
"#;

#[laravel::test]
async fn built_services_and_those_sharing_their_image_are_renamed(_app: Application) -> laravel::Result<()> {
    let build = stack_build(BUILT, "ghcr.io/acme/openoxide-7", 12).unwrap().unwrap();
    let image = "ghcr.io/acme/openoxide-7-my-web:12";
    assert_eq!(build.images, [("My_Web".to_string(), image.to_string())]);
    assert_eq!(build.yaml.matches(image).count(), 2, "{}", build.yaml);
    assert!(
        build.yaml.contains("worker:") && !build.yaml.contains("db:"),
        "{}",
        build.yaml
    );
    assert!(build.yaml.contains("version:"), "{}", build.yaml);
    assert_eq!(stack_build(COMPOSE, "openoxide-7", 12).unwrap(), None);
    Ok(())
}

async fn built_fixture() -> laravel::Result<Fixture> {
    let mut f = fixture().await?;
    update!(f.service {
        compose_yaml: Some(BUILT),
    })
    .await?;
    Ok(f)
}

#[laravel::test]
async fn built_images_are_pushed_to_the_registry_before_the_stack_deploys(_app: Application) -> laravel::Result<()> {
    let mut f = built_fixture().await?;
    let registry = create!(Registry {
        user_id: f.worker.user_id,
        name: "ghcr",
        registry_url: "ghcr.io/acme",
        username: "acme",
        password: "registry-secret",
    })
    .await?;
    update!(f.service {
        registry_id: Some(registry.id),
    })
    .await?;
    let done = deploy(&f, Outcome::Converges).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    let at = |words: &[&str]| {
        done.control
            .iter()
            .position(|command| words.iter().all(|word| command.contains(word)))
            .unwrap_or_else(|| panic!("{words:?}: {:#?}", done.control))
    };
    let image = format!("ghcr.io/acme/openoxide-{}-my-web:{}", f.service.id, done.record.id);
    let build = at(&[r#""compose""#, r#""build""#, "openoxide-build.yml"]);
    let push = at(&[r#""push""#, &image]);
    let stack = at(&[r#""stack""#, r#""deploy""#, "openoxide-build.yml"]);
    assert!(build < push && push < stack);
    // Build paths are relative to the user's file, so it has to come first.
    let command = &done.control[build];
    assert!(
        command.find("docker-compose.yml") < command.find("openoxide-build.yml"),
        "{command}"
    );
    Ok(())
}

#[laravel::test]
async fn a_multi_node_stack_that_builds_needs_a_registry(_app: Application) -> laravel::Result<()> {
    let f = built_fixture().await?;
    let done = deploy(&f, Outcome::Converges).await?;
    assert_eq!(done.record.status, DeploymentStatus::Failed, "{}", done.log);
    assert!(done.log.contains("Select a registry"), "{}", done.log);
    assert!(!used(&done.control, &[r#""build""#]), "{:#?}", done.control);
    assert!(
        !used(&done.control, &[r#""stack""#, r#""deploy""#]),
        "{:#?}",
        done.control
    );
    Ok(())
}

#[laravel::test]
async fn restarting_a_stack_does_not_wait_for_each_service(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let docker = ServerExecutor::new(&f.manager)
        .unwrap()
        .docker(std::time::Duration::from_secs(10));
    tokio::select! {
        result = restart_stack(&docker, "7") => result.unwrap(),
        stopped = answer(Outcome::Converges) => stopped?,
    }
    let sent = sent_to(&f.manager).await?;
    for name in ["7_web", "7_db"] {
        assert!(
            used(&sent, &[r#""update""#, r#""--force""#, r#""--detach""#, name]),
            "{sent:#?}"
        );
    }
    Ok(())
}
