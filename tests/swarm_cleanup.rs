//! What a two-node cluster is left holding after a delete, a redeploy, or a change of server or
//! deploy mode.

use std::cell::Cell;

use app::actions::services::{DeleteMode, UnreachableHosts, delete};
use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Deployment, DeploymentStatus, Project, Server,
    ServerStatus, ServerTransport, Service, ServiceKind, ServiceStatus, User,
};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Fixture {
    owner: User,
    manager: Server,
    worker: Server,
    service: Service,
    cluster: Cluster,
}

/// How the two fake hosts answer.
struct Cluster {
    worker_state: &'static str,
    worker_availability: &'static str,
    worker_listed: bool,
    worker_node_id: &'static str,
    manager_host: &'static str,
    worker_host: &'static str,
    worker_answers: bool,
    manager_active: bool,
    has_image: bool,
    extra_node: bool,
    deployed: Cell<bool>,
}

impl Default for Cluster {
    fn default() -> Self {
        Self {
            worker_state: "ready",
            worker_availability: "active",
            worker_listed: true,
            worker_node_id: "node-w1",
            manager_host: "host-m1",
            worker_host: "host-w1",
            worker_answers: true,
            manager_active: true,
            has_image: true,
            extra_node: false,
            deployed: Cell::new(false),
        }
    }
}

impl Cluster {
    fn reply(&self, on_manager: bool, payload: &str) -> (i32, String) {
        let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
        if !on_manager && !self.worker_answers {
            return (1, "Cannot connect to the Docker daemon".into());
        }
        let stack = "openoxide-svc-1";
        if has(&["config", "ls"]) || has(&["secret", "ls"]) {
            let kind = if has(&["config", "ls"]) { "file" } else { "env" };
            let rows = [format!("{stack}-{kind}-old"), format!("openoxide-svc-10-{kind}-other")]
                .map(|name| json!({ "ID": name, "Name": name }).to_string());
            return (0, rows.join("\n"));
        }
        if has(&["volume", "ls"]) && payload.contains("com.docker.stack.namespace") {
            return (0, json!({ "Name": format!("{stack}_data") }).to_string());
        }
        if has(&["info"]) {
            let active = !on_manager || self.manager_active;
            let info = json!({
                "LocalNodeState": if active { "active" } else { "inactive" },
                "ControlAvailable": on_manager && active,
                "NodeID": if on_manager { "node-m1" } else { self.worker_node_id },
            });
            return (0, info.to_string());
        }
        if has(&["stack", "deploy"]) {
            self.deployed.set(true);
            return (0, String::new());
        }
        if has(&["stack", "rm"]) {
            self.deployed.set(false);
            return (0, String::new());
        }
        if has(&["stack", "services"]) && self.deployed.get() {
            return (0, "openoxide-svc-1_app".into());
        }
        if has(&["network", "inspect"]) {
            let network = json!([{ "Id": "n1", "Name": "x", "Driver": "overlay", "Scope": "swarm" }]);
            return (0, network.to_string());
        }
        if has(&["node", "ls"]) {
            let mut rows = vec![json!({ "ID": "node-m1" }).to_string()];
            rows.extend(
                self.worker_listed
                    .then(|| json!({ "ID": self.worker_node_id }).to_string()),
            );
            return (0, rows.join("\n"));
        }
        if has(&["node", "inspect"]) {
            let node = |id: &str, role: &str, host: &str, state: &str, availability: &str| {
                json!({
                    "ID": id,
                    "Spec": { "Role": role, "Availability": availability },
                    "Description": { "Hostname": host },
                    "Status": { "State": state },
                })
            };
            let mut nodes = vec![node("node-m1", "manager", self.manager_host, "ready", "active")];
            if self.worker_listed {
                nodes.push(node(
                    self.worker_node_id,
                    "worker",
                    self.worker_host,
                    self.worker_state,
                    self.worker_availability,
                ));
            }
            if self.extra_node {
                nodes.push(node("node-x1", "worker", "host-x1", "ready", "active"));
            }
            return (0, json!(nodes).to_string());
        }
        if has(&["service", "inspect"]) {
            if !self.deployed.get() {
                return (1, "no such service".into());
            }
            let service = json!([{
                "ID": "svc1", "Version": { "Index": 5 },
                "Spec": { "Name": "s", "Mode": { "Replicated": { "Replicas": 1 } }, "TaskTemplate": {
                    "ForceUpdate": 0, "ContainerSpec": { "Image": "running:1" },
                } },
                "UpdateStatus": { "State": "completed", "StartedAt": "t0", "Message": "update completed" },
            }]);
            return (0, service.to_string());
        }
        if has(&["service", "ps"]) {
            let task = json!({ "ID": "t1", "Name": "s_app.1", "Image": "running:1", "Node": self.worker_host,
                "DesiredState": "Running", "CurrentState": "Running 2 seconds ago", "Error": "", "Ports": "" });
            return (0, task.to_string());
        }
        if has(&["image", "inspect"]) {
            if !self.has_image {
                return (1, "No such image".into());
            }
            let image =
                json!([{ "Id": "i1", "RepoDigests": [format!("registry.example.com/team/openoxide-svc-1@{DIGEST}")] }]);
            return (0, image.to_string());
        }
        (0, String::new())
    }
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

/// A service on `worker-1`, whose cluster is managed by `manager-1`.
async fn fixture(kind: ServiceKind) -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Swarmer",
        email: "swarm-target@example.com",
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
        slug: "swarm-target",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(worker.id),
        name: "web",
        kind: kind,
        port: 8080,
    })
    .await?;
    if kind == ServiceKind::Database {
        update!(service {
            image: Some("redis:7"),
            db_kind: Some("REDIS"),
        })
        .await?;
    } else {
        update!(service {
            source_type: Some("GIT"),
            repo_url: Some("https://github.com/example/app.git"),
        })
        .await?;
    }
    update!(service {
        deploy_mode: DeployMode::Swarm,
    })
    .await?;

    Ok(Fixture {
        owner,
        manager,
        worker,
        service,
        cluster: Cluster::default(),
    })
}

/// Runs `work` while both fake hosts answer.
async fn answering<T>(f: &Fixture, work: impl Future<Output = T>) -> laravel::Result<T> {
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let (code, output) = f.cluster.reply(command.server_id == f.manager.id, &command.payload);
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
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    tokio::select! {
        result = work => Ok(result),
        stopped = answers => {
            stopped?;
            unreachable!()
        }
    }
}

/// A finished deployment with its log and the commands each server was sent for it.
struct Deployed {
    record: Deployment,
    log: String,
    control: Vec<String>,
}

async fn deploy(f: &Fixture, rollback_of: Option<u64>) -> laravel::Result<Deployed> {
    AgentCommand::query().delete().await?;
    let queued = create!(Deployment {
        service_id: f.service.id,
        status: DeploymentStatus::Queued,
        rollback_of_id: rollback_of,
    })
    .await?;
    let job = DeployService {
        deployment_id: queued.id,
    };
    answering(f, job.handle()).await??;
    let record = Deployment::find_or_fail(queued.id).await?;
    Ok(Deployed {
        log: record.logs().await,
        record,
        control: sent_to(&f.manager).await?,
    })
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

async fn deployed_database() -> laravel::Result<Fixture> {
    let mut f = fixture(ServiceKind::Database).await?;
    update!(f.service {
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    f.cluster.deployed.set(true);
    Ok(f)
}

#[laravel::test]
async fn deleting_with_volumes_clears_secrets_configs_and_worker_volumes(_app: Application) -> laravel::Result<()> {
    let f = deployed_database().await?;
    let warnings = answering(
        &f,
        delete(
            f.service.clone(),
            true,
            DeleteMode::HostCleanup,
            &mut UnreachableHosts::default(),
        ),
    )
    .await??;
    assert_eq!(warnings.expect("deleted").warnings, Vec::<String>::new());

    let (control, target) = (sent_to(&f.manager).await?, sent_to(&f.worker).await?);
    for (object, name) in [
        (r#""config""#, "openoxide-svc-1-file-old"),
        (r#""secret""#, "openoxide-svc-1-env-old"),
    ] {
        assert!(used(&control, &[object, r#""rm""#, name]), "{control:#?}");
    }
    assert!(!used(&control, &["openoxide-svc-10-"]), "{control:#?}");
    for commands in [&control, &target] {
        assert!(
            used(commands, &[r#""volume""#, r#""rm""#, "openoxide-svc-1_data"]),
            "{commands:#?}"
        );
    }
    Ok(())
}

#[laravel::test]
async fn volumes_that_cannot_be_reached_are_reported(_app: Application) -> laravel::Result<()> {
    let mut f = deployed_database().await?;
    f.cluster.extra_node = true;
    f.cluster.worker_answers = false;
    let warnings = answering(
        &f,
        delete(
            f.service.clone(),
            true,
            DeleteMode::HostCleanup,
            &mut UnreachableHosts::default(),
        ),
    )
    .await??
    .expect("deleted")
    .warnings;

    let all = warnings.join("\n");
    assert!(all.contains("worker-1"), "{all}");
    assert!(all.contains("host-x1"), "{all}");
    assert!(Service::find(f.service.id).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn a_redeploy_drops_the_configs_and_secrets_it_replaced(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    update!(f.service {
        env_vars_encrypted: Some("API_KEY=hunter2\nAPI_KEY_FILE=/run/secrets/API_KEY"),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    for name in ["openoxide-svc-1-file-old", "openoxide-svc-1-env-old"] {
        assert!(used(&done.control, &[r#""rm""#, name]), "{:#?}", done.control);
    }
    assert!(!used(&done.control, &[r#""rm""#, "openoxide-svc-10-"]));
    // The secret this deploy made is not among the ones removed.
    assert_eq!(
        done.control
            .iter()
            .filter(|command| command.contains(r#""secret""#) && command.contains(r#""rm""#))
            .count(),
        1,
        "{:#?}",
        done.control
    );
    Ok(())
}

#[laravel::test]
async fn leaving_swarm_mode_removes_the_stack_and_keeps_the_data(app: Application) -> laravel::Result<()> {
    let f = deployed_database().await?;
    let response = answering(&f, async {
        app.patch(format!("/services/{}", f.service.id))
            .acting_as(&f.owner)
            .json(json!({ "deploy_mode": "standalone" }))
            .await
    })
    .await?;
    response.assert_redirect_to(format!("/services/{}", f.service.id));

    let control = sent_to(&f.manager).await?;
    assert!(used(&control, &[r#""stack""#, r#""rm""#]), "{control:#?}");
    assert!(!used(&control, &[r#""volume""#, r#""rm""#]), "{control:#?}");
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.deploy_mode, DeployMode::Standalone);
    assert_eq!(service.status, ServiceStatus::Idle);
    Ok(())
}

#[laravel::test]
async fn a_move_off_an_unreachable_server_is_saved_with_a_warning(app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    update!(f.service {
        deploy_mode: DeployMode::Standalone,
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    f.cluster.worker_answers = false;
    let response = answering(&f, async {
        app.patch(format!("/services/{}", f.service.id))
            .acting_as(&f.owner)
            .json(json!({ "server_id": f.manager.id }))
            .await
    })
    .await?;
    let status = response.session("status").unwrap_or_default().to_string();
    assert!(status.contains("worker-1 could not be removed"), "{status}");

    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.server_id, Some(f.manager.id));
    Ok(())
}
