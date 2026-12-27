//! Backups of cluster services: services are scaled through the manager, data is copied on the node
//! that holds it. Both hosts are answered by fake agents.

use app::jobs::{BackupOperation, RunServiceBackup};
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Destination, Project, ScheduleStatus, Server,
    ServerStatus, ServerTransport, Service, ServiceBackup, ServiceKind, User,
};
use app::services::deploy::data_dir;
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

struct Fixture {
    manager: Server,
    worker: Server,
    service: Service,
    backup: ServiceBackup,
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

/// An unpinned Swarm Redis assigned to the manager, with a queued backup of its data directory.
async fn fixture() -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Operator",
        email: "backup-nodes@example.com",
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
        slug: "backup-nodes",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(manager.id),
        name: "db",
        kind: ServiceKind::Database,
    })
    .await?;
    update!(service {
        deploy_mode: DeployMode::Swarm,
        db_kind: Some("redis"),
    })
    .await?;
    let destination = create!(Destination {
        user_id: owner.id,
        name: "bucket",
        bucket: "backups",
        access_key: "AKIAEXAMPLE",
        secret_access_key: "very-secret-key",
    })
    .await?;
    let volume = data_dir(service.id);
    let mut backup = create!(ServiceBackup {
        service_id: service.id,
        destination_id: Some(destination.id),
        name: "nightly",
        volume_name: volume.as_str(),
        prefix: None::<String>,
    })
    .await?;
    update!(backup {
        last_status: Some(ScheduleStatus::Queued),
        run_id: Some("run-1"),
    })
    .await?;

    Ok(Fixture {
        manager,
        worker,
        service,
        backup,
    })
}

/// A two-node cluster whose running tasks are on the named hosts.
#[derive(Default)]
struct Cluster {
    shared_hostname: bool,
    tasks: &'static [&'static str],
}

impl Cluster {
    fn reply(&self, f: &Fixture, payload: &str, scaled_down: bool) -> String {
        let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
        let name = format!("openoxide-svc-{}_app", f.service.id);
        if has(&["info"]) {
            return json!({ "LocalNodeState": "active", "ControlAvailable": true, "NodeID": "node-m1" }).to_string();
        }
        if has(&["node", "ls"]) {
            return format!("{}\n{}", json!({ "ID": "node-m1" }), json!({ "ID": "node-w1" }));
        }
        if has(&["node", "inspect"]) {
            let node = |id: &str, role: &str, host: &str| {
                json!({
                    "ID": id,
                    "Spec": { "Role": role, "Availability": "active" },
                    "Description": { "Hostname": host },
                    "Status": { "State": "ready" },
                })
            };
            return json!([
                node(
                    "node-m1",
                    "manager",
                    if self.shared_hostname { "ubuntu" } else { "host-m1" }
                ),
                node(
                    "node-w1",
                    "worker",
                    if self.shared_hostname { "ubuntu" } else { "host-w1" }
                ),
            ])
            .to_string();
        }
        if has(&["service", "ps"]) {
            let tasks: Vec<String> = self
                .tasks
                .iter()
                .enumerate()
                .map(|(slot, host)| {
                    json!({ "ID": format!("t{slot}"), "Name": format!("{name}.{}", slot + 1), "Image": "postgres",
                        "Node": host, "DesiredState": "Running", "CurrentState": "Running 2 seconds ago",
                        "Error": "", "Ports": "" })
                    .to_string()
                })
                .collect();
            return tasks.join("\n");
        }
        if has(&["service", "inspect"]) {
            return json!([{ "Spec": { "Mode": { "Replicated": { "Replicas": 1 } } } }]).to_string();
        }
        if has(&["container", "ls"]) && !scaled_down {
            let labels = format!("com.docker.swarm.service.name={name}");
            return json!({ "ID": "c0ffee", "Labels": labels, "State": "running" }).to_string();
        }
        String::new()
    }
}

/// Runs the queued backup while both fake hosts answer, and returns what each was asked.
async fn backed_up(f: &Fixture, cluster: Cluster) -> laravel::Result<(ServiceBackup, Vec<(u64, String)>)> {
    let job = RunServiceBackup {
        backup_id: f.backup.id,
        run_id: "run-1".into(),
        operation: BackupOperation::Backup,
    };
    let answers = async {
        let mut scaled_down = false;
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let output = cluster.reply(f, &command.payload, scaled_down);
                scaled_down |= command.payload.contains("_app=0\"");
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
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    tokio::select! {
        result = job.handle() => result?,
        stopped = answers => {
            stopped?;
            unreachable!()
        }
    }
    let commands = AgentCommand::query()
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| (command.server_id, command.payload.into_inner()))
        .collect();

    Ok((ServiceBackup::find_or_fail(f.backup.id).await?, commands))
}

fn servers_of(commands: &[(u64, String)], needle: &str) -> Vec<u64> {
    commands
        .iter()
        .filter(|(_, payload)| payload.contains(needle))
        .map(|(server, _)| *server)
        .collect()
}

#[laravel::test]
async fn a_database_placed_on_a_worker_is_scaled_by_the_manager_and_copied_there(
    _app: Application,
) -> laravel::Result<()> {
    let f = fixture().await?;

    let (backup, commands) = backed_up(
        &f,
        Cluster {
            tasks: &["host-w1"],
            ..Cluster::default()
        },
    )
    .await?;

    assert_eq!(
        backup.last_status,
        Some(ScheduleStatus::Succeeded),
        "{:?} {commands:?}",
        backup.last_output
    );
    assert_eq!(servers_of(&commands, "_app=0\""), [f.manager.id]);
    assert_eq!(servers_of(&commands, "_app=1\""), [f.manager.id]);
    let copies = servers_of(&commands, "rclone");
    assert!(!copies.is_empty());
    assert!(copies.iter().all(|server| *server == f.worker.id), "{commands:?}");

    Ok(())
}

#[laravel::test]
async fn tasks_on_two_nodes_are_refused_before_anything_is_touched(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let tasks = Cluster {
        tasks: &["host-m1", "host-w1"],
        ..Cluster::default()
    };

    let (backup, commands) = backed_up(&f, tasks).await?;

    assert_eq!(backup.last_status, Some(ScheduleStatus::Failed));
    let output = backup.last_output.unwrap_or_default();
    assert!(output.contains("manager-1") && output.contains("worker-1"), "{output}");
    assert!(servers_of(&commands, "rclone").is_empty());
    assert!(servers_of(&commands, "scale").is_empty());

    Ok(())
}

#[laravel::test]
async fn a_stopped_unpinned_database_is_not_backed_up_from_a_guessed_node(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;

    let (backup, commands) = backed_up(&f, Cluster::default()).await?;

    assert_eq!(backup.last_status, Some(ScheduleStatus::Failed));
    assert!(
        backup
            .last_output
            .is_some_and(|output| output.contains("pin it to one node"))
    );
    assert!(servers_of(&commands, "rclone").is_empty());

    Ok(())
}

#[laravel::test]
async fn a_task_on_an_unregistered_node_names_the_node(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let mut worker = f.worker.clone();
    update!(worker {
        swarm_node_id: Some("node-gone"),
    })
    .await?;
    assert_eq!(f.service.server_id, Some(f.manager.id));

    let (backup, _) = backed_up(
        &f,
        Cluster {
            tasks: &["host-w1"],
            ..Cluster::default()
        },
    )
    .await?;

    assert_eq!(backup.last_status, Some(ScheduleStatus::Failed));
    assert!(backup.last_output.is_some_and(|output| output.contains("host-w1")));

    Ok(())
}

#[laravel::test]
async fn a_pinned_backup_is_copied_from_its_node_id_when_hostnames_repeat(_app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    update!(f.service {
        swarm_settings: Some(json!({ "pinned_node": "ubuntu", "pinned_node_id": "node-w1" }).to_string()),
    })
    .await?;
    let cluster = Cluster {
        shared_hostname: true,
        ..Cluster::default()
    };

    let (backup, commands) = backed_up(&f, cluster).await?;

    assert_eq!(
        backup.last_status,
        Some(ScheduleStatus::Succeeded),
        "{:?}",
        backup.last_output
    );
    let copies = servers_of(&commands, "rclone");
    assert!(
        !copies.is_empty() && copies.iter().all(|server| *server == f.worker.id),
        "{commands:?}"
    );

    Ok(())
}
