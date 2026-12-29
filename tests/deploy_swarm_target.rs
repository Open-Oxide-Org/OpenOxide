//! Swarm deployments across two servers: which one gets the cluster commands, which one builds and
//! keeps the data, and what is refused before either is changed.

use std::cell::Cell;

use app::actions::services::{DeleteMode, UnreachableHosts, delete};
use app::jobs::DeployService;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Deployment, DeploymentStatus, Project, Registry, Server,
    ServerStatus, ServerTransport, Service, ServiceDomain, ServiceKind, SwarmTarget, User,
};
use app::services::deploy::swarm::settings::SwarmSettings;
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
    /// The worker's id in the manager's node list.
    listed_node_id: &'static str,
    manager_host: &'static str,
    worker_host: &'static str,
    worker_answers: bool,
    manager_active: bool,
    has_image: bool,
    deployed: Cell<bool>,
}

impl Default for Cluster {
    fn default() -> Self {
        Self {
            worker_state: "ready",
            worker_availability: "active",
            worker_listed: true,
            worker_node_id: "node-w1",
            listed_node_id: "node-w1",
            manager_host: "host-m1",
            worker_host: "host-w1",
            worker_answers: true,
            manager_active: true,
            has_image: true,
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
                    .then(|| json!({ "ID": self.listed_node_id }).to_string()),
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
                    self.listed_node_id,
                    "worker",
                    self.worker_host,
                    self.worker_state,
                    self.worker_availability,
                ));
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
    target: Vec<String>,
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
        target: sent_to(&f.worker).await?,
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

/// Neither server was asked to build, store or deploy anything.
fn assert_untouched(done: &Deployed) {
    assert_eq!(done.record.status, DeploymentStatus::Failed, "{}", done.log);
    for commands in [&done.control, &done.target] {
        for word in [
            r#""git""#,
            r#""mkdir""#,
            r#""install""#,
            r#""build""#,
            r#""deploy""#,
            r#""init""#,
            r#""login""#,
        ] {
            assert!(!used(commands, &[word]), "{word} was sent: {commands:#?}\n{}", done.log);
        }
    }
}

#[laravel::test]
async fn an_app_on_a_worker_is_built_there_and_deployed_from_the_manager(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    // Several replicas share one image when they all run on the node that built it.
    update!(f.service { replicas: 2 }).await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    assert!(used(&done.target, &[r#""git""#]), "{:#?}", done.target);
    assert!(!used(&done.control, &[r#""git""#]), "{:#?}", done.control);
    assert!(!used(&done.control, &["Dockerfile"]) && !used(&done.control, &["railpack"]));
    assert!(used(
        &done.control,
        &[r#""stack""#, r#""deploy""#, "--prune", "--with-registry-auth", "never"]
    ));
    for cluster_command in [r#""stack""#, r#""service""#, r#""config""#, r#""node""#] {
        assert!(!used(&done.target, &[cluster_command]), "{:#?}", done.target);
    }
    assert!(!used(&done.target, &[r#""push""#]));

    assert!(used(&done.control, &["node.id == node-w1"]), "{:#?}", done.control);
    let snapshot = done.record.compose_snapshot.unwrap_or_default();
    assert!(snapshot.contains("node.id == node-w1"), "{snapshot}");
    assert!(
        done.log.contains("Control: manager-1 (node host-m1, manager)"),
        "{}",
        done.log
    );
    assert!(
        done.log.contains("Target: worker-1 (node host-w1, worker)"),
        "{}",
        done.log
    );
    assert!(done.log.contains("Running on host-w1"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn both_servers_sign_in_and_the_worker_pushes_when_a_registry_is_set(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    let registry = create!(Registry {
        user_id: f.owner.id,
        name: "team",
        registry_url: "registry.example.com/team",
        username: "bot",
        password: "registry-password",
    })
    .await?;
    update!(f.service {
        registry_id: Some(registry.id),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    assert!(used(&done.target, &[r#""login""#]), "{:#?}", done.target);
    assert!(used(&done.control, &[r#""login""#]), "{:#?}", done.control);
    assert!(used(&done.target, &[r#""push""#]) && !used(&done.control, &[r#""push""#]));
    // By digest, still on the chosen node, and resolved through the registry.
    assert!(used(&done.control, &[DIGEST, "node.id == node-w1"]));
    assert!(!used(&done.control, &["--resolve-image"]));
    assert!(!done.log.contains("registry-password"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn a_database_keeps_its_data_on_the_chosen_worker(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Database).await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    let data_dir = app::services::deploy::data_dir(f.service.id);
    assert!(
        used(&done.target, &[r#""mkdir""#, data_dir.as_str()]),
        "{:#?}",
        done.target
    );
    assert!(!used(&done.control, &[r#""mkdir""#, data_dir.as_str()]));
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.swarm().unwrap().pinned_node.as_deref(), Some("host-w1"));

    // The live node list proves the data is on the target even with no stored cluster snapshot.
    let again = deploy(&f, None).await?;
    assert_eq!(again.record.status, DeploymentStatus::Succeeded, "{}", again.log);
    Ok(())
}

#[laravel::test]
async fn a_database_is_never_started_away_from_its_data(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::Database).await?;
    update!(f.service {
        swarm_settings: Some(json!({ "pinned_node": "host-m1" }).to_string()),
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_untouched(&done);
    assert!(done.log.contains("Data is on host-m1"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn unpinned_data_does_not_follow_a_failover_to_another_manager(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::Database).await?;
    // Recorded as a manager, but it no longer answers as one, so `manager-1` takes over.
    update!(f.worker {
        swarm_role: Some("manager"),
    })
    .await?;
    update!(f.service {
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_untouched(&done);
    assert!(
        done.log.contains("worker-1 does not answer as a manager"),
        "{}",
        done.log
    );
    Ok(())
}

#[laravel::test]
async fn a_worker_that_cannot_run_tasks_is_refused_before_building(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    let cases = [
        (
            Cluster {
                worker_availability: "drain",
                ..Cluster::default()
            },
            "worker-1 is drained",
        ),
        (
            Cluster {
                worker_availability: "pause",
                ..Cluster::default()
            },
            "worker-1 is paused",
        ),
        (
            Cluster {
                worker_state: "down",
                ..Cluster::default()
            },
            "worker-1 is down",
        ),
        (
            Cluster {
                worker_listed: false,
                ..Cluster::default()
            },
            "worker-1 is no longer in this cluster",
        ),
        (
            Cluster {
                worker_answers: false,
                ..Cluster::default()
            },
            "worker-1 cannot be reached",
        ),
        (
            Cluster {
                worker_node_id: "node-w2",
                ..Cluster::default()
            },
            "under another node id",
        ),
    ];
    for (cluster, reason) in cases {
        f.cluster = cluster;
        let done = deploy(&f, None).await?;
        assert_untouched(&done);
        assert!(done.log.contains(reason), "expected `{reason}`: {}", done.log);
    }

    f.cluster = Cluster::default();
    for (placement, reason) in [
        (json!({ "Constraints": ["node.role==manager"] }), "node.role == manager"),
        (
            json!({ "Constraints": ["node.labels.disk==ssd"] }),
            "node.labels.disk == ssd",
        ),
        (
            json!({ "Constraints": ["node.hostname==host-m1"] }),
            "contradicts the target node host-w1",
        ),
        (json!({ "MaxReplicas": 1 }), "allows 1 per node"),
    ] {
        update!(f.service {
            replicas: 2,
            swarm_settings: Some(json!({ "placement": placement }).to_string()),
        })
        .await?;
        let done = deploy(&f, None).await?;
        assert_untouched(&done);
        assert!(done.log.contains(reason), "expected `{reason}`: {}", done.log);
    }
    Ok(())
}

#[laravel::test]
async fn a_server_out_of_its_cluster_never_starts_a_new_one(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    f.cluster.manager_active = false;
    update!(f.service {
        server_id: Some(f.manager.id),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_untouched(&done);
    assert!(
        done.log.contains("manager-1 dropped out of its cluster"),
        "{}",
        done.log
    );

    update!(f.manager {
        swarm_state: None::<String>,
        swarm_role: None::<String>,
        swarm_node_id: None::<String>,
        swarm_cluster_id: None::<String>,
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_untouched(&done);
    assert!(done.log.contains("manager-1 is not in a Swarm"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn an_unpinned_app_without_a_registry_stays_where_it_was_built(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    update!(f.service {
        swarm_target: Some(SwarmTarget::Anywhere),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);
    // The chosen server is still the ingress, so only its route file is looked at.
    assert!(
        done.target.iter().all(|command| command.contains("traefik/dynamic")),
        "{:#?}",
        done.target
    );
    assert!(used(&done.control, &[r#""git""#]));
    assert!(used(&done.control, &["node.id == node-m1"]));
    assert!(done.log.contains("Target: any node"), "{}", done.log);
    assert!(done.log.contains("the image stays on manager-1"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn a_rollback_to_a_local_image_stays_on_its_node(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    let image = format!("openoxide-svc-{}:7", f.service.id);
    let earlier = create!(Deployment {
        service_id: f.service.id,
        status: DeploymentStatus::Succeeded,
        image_ref: Some(image.as_str()),
        rollbackable: true,
    })
    .await?;

    let done = deploy(&f, Some(earlier.id)).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);
    assert!(used(&done.control, &["node.id == node-w1", image.as_str()]));
    assert!(!used(&done.target, &[r#""git""#]) && !used(&done.control, &[r#""git""#]));

    f.cluster = Cluster {
        has_image: false,
        ..Cluster::default()
    };
    let done = deploy(&f, Some(earlier.id)).await?;
    assert_untouched(&done);
    assert!(done.log.contains("is not on worker-1"), "{}", done.log);
    Ok(())
}

#[laravel::test]
async fn deleting_a_pinned_service_clears_its_worker_too(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    update!(f.service {
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    f.cluster.deployed.set(true);
    let source = format!("/opt/openoxide/apps/{}", f.service.id);
    let warnings = answering(
        &f,
        delete(
            f.service.clone(),
            false,
            DeleteMode::HostCleanup,
            &mut UnreachableHosts::default(),
        ),
    )
    .await??;
    assert_eq!(warnings.expect("deleted").warnings, Vec::<String>::new());

    let (control, target) = (sent_to(&f.manager).await?, sent_to(&f.worker).await?);
    assert!(used(&control, &[r#""stack""#, r#""rm""#]), "{control:#?}");
    assert!(!used(&target, &[r#""stack""#]), "{target:#?}");
    assert!(used(&target, &[r#""rm""#, source.as_str()]), "{target:#?}");
    assert!(used(&target, &[r#""image""#, r#""ls""#]), "{target:#?}");
    Ok(())
}

#[laravel::test]
async fn a_domain_is_routed_on_the_chosen_worker_and_not_on_its_manager(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App).await?;
    create!(ServiceDomain {
        service_id: f.service.id,
        host: "shop.example.com",
        port: 8080,
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    let file = format!("traefik/dynamic/openoxide-svc-{}.yml", f.service.id);
    let alias = format!("http://openoxide-svc-{}:8080", f.service.id);
    assert!(used(&done.target, &["tee", &file, &alias]), "{}", done.log);
    assert!(!used(&done.control, &["tee", &file]), "{:#?}", done.control);
    // The copy an earlier release wrote on the manager is cleared.
    assert!(used(&done.control, &[r#""rm""#, &file]), "{:#?}", done.control);
    Ok(())
}

async fn saved_settings(f: &Fixture) -> laravel::Result<SwarmSettings> {
    Ok(Service::find_or_fail(f.service.id).await?.swarm().unwrap())
}

#[laravel::test]
async fn a_pin_names_its_node_by_id_when_hostnames_repeat(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::Database).await?;
    f.cluster.manager_host = "ubuntu";
    f.cluster.worker_host = "ubuntu";
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);

    let settings = saved_settings(&f).await?;
    assert_eq!(settings.pinned_node.as_deref(), Some("ubuntu"));
    assert_eq!(settings.pinned_node_id.as_deref(), Some("node-w1"));
    assert_eq!(settings.pinned_server_id, Some(f.worker.id));

    // Another node of the same name is not where the data is.
    update!(f.service {
        server_id: Some(f.manager.id),
        swarm_target: Some(SwarmTarget::Pinned),
        swarm_settings: Some(settings.to_json()),
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    let moved = deploy(&f, None).await?;
    assert_untouched(&moved);
    Ok(())
}

#[laravel::test]
async fn a_hostname_only_pin_gains_the_node_id(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::Database).await?;
    update!(f.service {
        swarm_settings: Some(json!({ "pinned_node": "host-w1" }).to_string()),
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);
    let settings = saved_settings(&f).await?;
    assert_eq!(settings.pinned_node_id.as_deref(), Some("node-w1"));
    assert_eq!(settings.pinned_server_id, Some(f.worker.id));
    Ok(())
}

#[laravel::test]
async fn a_pin_follows_its_server_into_the_cluster_again(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::Database).await?;
    f.cluster.manager_host = "ubuntu";
    f.cluster.worker_host = "ubuntu";
    f.cluster.worker_node_id = "node-w2";
    f.cluster.listed_node_id = "node-w2";
    update!(f.worker {
        swarm_node_id: Some("node-w2"),
    })
    .await?;
    let pin = json!({ "pinned_node": "ubuntu", "pinned_node_id": "node-w1", "pinned_server_id": f.worker.id });
    update!(f.service {
        swarm_settings: Some(pin.to_string()),
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    let done = deploy(&f, None).await?;
    assert_eq!(done.record.status, DeploymentStatus::Succeeded, "{}", done.log);
    assert_eq!(saved_settings(&f).await?.pinned_node_id.as_deref(), Some("node-w2"));
    Ok(())
}
