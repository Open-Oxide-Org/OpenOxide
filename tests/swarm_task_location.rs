//! Following Swarm tasks to the node they run on: the location helper, the task list, scheduled
//! commands and per-service usage, over a manager and a worker answered by fake agents.

use app::jobs::RunSchedule;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Project, Schedule, ScheduleStatus, Server, ServerStatus,
    ServerTransport, Service, ServiceKind, User,
};
use app::services::agent::session::store_service_stats;
use app::services::agent::types::ContainerStat;
use app::services::deploy::swarm::task_location::{LocationError, member_of, task_location};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

struct Fixture {
    owner: User,
    manager: Server,
    worker: Server,
    service: Service,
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

/// A service assigned to the manager of a manager and worker cluster.
async fn fixture(kind: ServiceKind) -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Swarmer",
        email: "task-location@example.com",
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
        slug: "task-location",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(manager.id),
        name: "web",
        kind: kind,
        port: 8080,
    })
    .await?;
    if kind == ServiceKind::Compose {
        update!(service {
            compose_type: Some("stack"),
            compose_yaml: Some("services:\n  api:\n    image: nginx\n"),
        })
        .await?;
    } else {
        update!(service {
            deploy_mode: DeployMode::Swarm,
        })
        .await?;
    }

    Ok(Fixture {
        owner,
        manager,
        worker,
        service,
    })
}

/// How the fake cluster answers. The one task, `t1`, runs on the worker.
struct Cluster {
    manager_host: &'static str,
    worker_host: &'static str,
}

impl Default for Cluster {
    fn default() -> Self {
        Self {
            manager_host: "host-m1",
            worker_host: "host-w1",
        }
    }
}

impl Cluster {
    fn reply(&self, f: &Fixture, on_manager: bool, payload: &str) -> String {
        let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
        let id = f.service.id;
        let (stack, member) = if f.service.is_stack() {
            (id.to_string(), "api")
        } else {
            (format!("openoxide-svc-{id}"), "app")
        };
        if has(&["info"]) {
            let node = if on_manager { "node-m1" } else { "node-w1" };
            return json!({ "LocalNodeState": "active", "ControlAvailable": on_manager, "NodeID": node }).to_string();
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
                node("node-m1", "manager", self.manager_host),
                node("node-w1", "worker", self.worker_host),
            ])
            .to_string();
        }
        if has(&["stack", "services"]) {
            return format!("{stack}_{member}");
        }
        if has(&["service", "ps"]) {
            return json!({ "ID": "t1", "Name": format!("{stack}_{member}.1"), "Image": "nginx",
                "Node": self.worker_host, "DesiredState": "Running", "CurrentState": "Running 2 seconds ago",
                "Error": "", "Ports": "" })
            .to_string();
        }
        if payload.contains("label=com.docker.swarm.service.name=") {
            if on_manager {
                return String::new();
            }
            if payload.contains("{{.Names}}") {
                return format!("{stack}_{member}.1.t1");
            }
            return json!({ "ID": "c0ffee", "Names": format!("{stack}_{member}.1.t1") }).to_string();
        }
        String::new()
    }
}

/// Runs `work` while both fake hosts answer.
async fn answering<T>(f: &Fixture, cluster: &Cluster, work: impl IntoFuture<Output = T>) -> laravel::Result<T> {
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let output = cluster.reply(f, command.server_id == f.manager.id, &command.payload);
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
        result = work.into_future() => Ok(result),
        stopped = answers => {
            stopped?;
            unreachable!()
        }
    }
}

#[test]
fn a_task_name_says_which_stack_member_it_runs() {
    assert_eq!(member_of("7", "7_api.1"), Some("api"));
    assert_eq!(member_of("openoxide-svc-7", "openoxide-svc-7_app.2"), Some("app"));
    assert_eq!(member_of("7", "71_api.1"), None);
}

#[laravel::test]
async fn a_stack_task_on_a_worker_is_located_there(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Compose).await?;

    let location = answering(
        &f,
        &Cluster::default(),
        task_location(&f.service, &f.manager, None, None),
    )
    .await?
    .expect("the task has a location");

    assert_eq!(location.server.id, f.worker.id);
    assert_eq!(location.node_id.as_deref(), Some("node-w1"));
    assert_eq!(location.component, "api");
    Ok(())
}

#[laravel::test]
async fn nodes_sharing_a_hostname_are_told_apart_by_the_container(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App).await?;
    let cluster = Cluster {
        manager_host: "ubuntu",
        worker_host: "ubuntu",
    };

    let location = answering(&f, &cluster, task_location(&f.service, &f.manager, None, None))
        .await?
        .expect("the task has a location");

    assert_eq!(location.server.id, f.worker.id);
    Ok(())
}

#[laravel::test]
async fn a_task_on_an_unregistered_node_names_the_node(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App).await?;
    let mut worker = f.worker.clone();
    update!(worker {
        swarm_node_id: Some("node-gone"),
    })
    .await?;

    let located = answering(
        &f,
        &Cluster::default(),
        task_location(&f.service, &f.manager, None, None),
    )
    .await?;

    assert_eq!(located.unwrap_err(), LocationError::Unregistered("host-w1".into()));
    Ok(())
}

#[laravel::test]
async fn a_stack_lists_its_tasks_with_the_worker_they_run_on(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Compose).await?;
    let url = format!("/services/{}/swarm/tasks", f.service.id);

    let response = answering(&f, &Cluster::default(), app.get(url).acting_as(&f.owner)).await?;

    response
        .assert_ok()
        .assert_json_path("0.server_id", f.worker.id)
        .assert_json_path("0.node", "host-w1");
    Ok(())
}

#[laravel::test]
async fn a_scheduled_command_runs_on_the_node_of_the_task(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Compose).await?;
    let schedule = create!(Schedule {
        user_id: f.owner.id,
        service_id: Some(f.service.id),
        name: "sweep",
        cron_expression: "0 * * * *",
        command: "sweep-now",
        service_name: Some("api"),
        last_status: Some(ScheduleStatus::Queued),
        run_id: Some("run-1"),
    })
    .await?;
    let job = RunSchedule {
        schedule_id: schedule.id,
        run_id: "run-1".to_string(),
    };

    answering(&f, &Cluster::default(), app.job(job))
        .await?
        .assert_succeeded();

    let ran_on: Vec<u64> = AgentCommand::query()
        .get()
        .await?
        .into_iter()
        .filter(|command| command.payload.contains("sweep-now"))
        .map(|command| command.server_id)
        .collect();
    assert_eq!(ran_on, [f.worker.id]);
    Ok(())
}

fn sample(name: &str, cpu_percent: f64, mem_used: u64) -> ContainerStat {
    ContainerStat {
        name: name.to_string(),
        cpu_percent,
        mem_used,
        mem_limit: 1000,
        compose_project: None,
        net_rx: 0,
        net_tx: 0,
        block_read: 0,
        block_write: 0,
        health: None,
        restart_count: None,
    }
}

async fn usage(service: &Service) -> laravel::Result<(Option<f64>, Option<i64>)> {
    let service = Service::find_or_fail(service.id).await?;
    Ok((service.stats_cpu_percent, service.stats_mem_used))
}

#[laravel::test]
async fn usage_of_a_swarm_service_is_summed_over_its_nodes(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App).await?;
    let id = f.service.id;
    let on_manager = sample(&format!("openoxide-svc-{id}_app.1.aaa"), 1.0, 100);
    let on_worker = sample(&format!("openoxide-svc-{id}_app.2.bbb"), 2.0, 200);

    store_service_stats(f.manager.id, std::slice::from_ref(&on_manager)).await?;
    store_service_stats(f.worker.id, &[on_worker]).await?;
    assert_eq!(usage(&f.service).await?, (Some(3.0), Some(300)));

    store_service_stats(f.manager.id, &[]).await?;
    assert_eq!(usage(&f.service).await?, (Some(2.0), Some(200)));

    store_service_stats(f.worker.id, &[]).await?;
    assert_eq!(usage(&f.service).await?, (None, None));
    Ok(())
}

#[laravel::test]
async fn a_stack_task_on_a_worker_counts_towards_its_stack(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Compose).await?;
    let task = sample(&format!("{}_api.1.abc", f.service.id), 4.0, 400);

    store_service_stats(f.worker.id, &[task]).await?;
    store_service_stats(f.manager.id, &[]).await?;

    assert_eq!(usage(&f.service).await?, (Some(4.0), Some(400)));
    Ok(())
}

#[laravel::test]
async fn a_standalone_service_keeps_the_usage_of_its_own_server(_app: Application) -> laravel::Result<()> {
    let mut f = fixture(ServiceKind::App).await?;
    update!(f.service {
        deploy_mode: DeployMode::Standalone,
    })
    .await?;
    let name = format!("openoxide-svc-{}", f.service.id);

    store_service_stats(f.manager.id, &[sample(&name, 1.0, 100)]).await?;
    store_service_stats(f.worker.id, &[sample(&name, 9.0, 900)]).await?;

    assert_eq!(usage(&f.service).await?, (Some(1.0), Some(100)));
    Ok(())
}
