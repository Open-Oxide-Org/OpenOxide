//! Which node of a cluster holds a service's Traefik file: the server the user picked, and no other.

use app::jobs::SyncRoutes;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Project, Server, ServerStatus, ServerTransport, Service,
    ServiceDomain, ServiceKind, User,
};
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

fn reply(on_manager: bool, payload: &str) -> String {
    let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
    if has(&["info"]) {
        let node = if on_manager { "node-m1" } else { "node-w1" };
        return json!({ "LocalNodeState": "active", "ControlAvailable": on_manager, "NodeID": node }).to_string();
    }
    if has(&["stack", "services"]) {
        return "7_web".into();
    }
    if has(&["network", "inspect"]) {
        return json!([{ "Id": "n1", "Name": "x", "Driver": "overlay", "Scope": "swarm" }]).to_string();
    }
    if has(&["service", "inspect"]) {
        let networks = json!([{ "Target": "n1" }]);
        return json!([{ "ID": "svc1", "Version": { "Index": 1 },
            "Spec": { "Name": "7_web", "TaskTemplate": { "Networks": networks } } }])
        .to_string();
    }
    // The proxy's mount listing; anything else reads as a running proxy.
    if payload.contains(".Mounts") {
        return String::new();
    }
    "running|0|".into()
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

/// A compose stack with a domain on `worker-1`, whose cluster is managed by `manager-1`.
async fn fixture() -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Router",
        email: "routing-cluster@example.com",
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
        slug: "routing-cluster",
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
        compose_yaml: Some("services:\n  web:\n    image: nginx:1.27\n"),
    })
    .await?;
    // The fake manager lists `7_web`, and a stack's project is its service id.
    assert_ne!(service.id, 0);
    create!(ServiceDomain {
        service_id: service.id,
        host: "shop.example.com",
        port: 8080,
        service_name: Some("web"),
    })
    .await?;
    Ok(Fixture {
        owner,
        manager,
        worker,
        service,
    })
}

/// Runs the job while both fake hosts answer, returning what the manager and the worker were sent.
async fn sync(f: &Fixture, server: &Server) -> laravel::Result<(Vec<String>, Vec<String>)> {
    AgentCommand::query().delete().await?;
    let job = SyncRoutes {
        service_id: f.service.id,
        server_id: server.id,
    };
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let output = reply(command.server_id == f.manager.id, &command.payload)
                    .replace("7_web", &format!("{}_web", f.service.id));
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
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    tokio::select! {
        result = job.handle() => result?,
        stopped = answers => stopped?,
    }
    Ok((sent_to(&f.manager).await?, sent_to(&f.worker).await?))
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

fn file(f: &Fixture) -> String {
    format!("traefik/dynamic/openoxide-svc-{}.yml", f.service.id)
}

#[laravel::test]
async fn a_stack_is_inspected_on_the_manager_and_routed_on_its_worker(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let (manager, worker) = sync(&f, &f.worker).await?;

    let upstream = format!("http://{}_web:8080", f.service.id);
    assert!(used(&manager, &[r#""stack""#, r#""services""#]), "{manager:#?}");
    assert!(!used(&worker, &[r#""stack""#]), "{worker:#?}");
    assert!(used(&worker, &["tee", &file(&f), &upstream]), "{worker:#?}");
    assert!(!used(&manager, &["tee", &file(&f)]), "{manager:#?}");
    assert!(used(&manager, &[r#""rm""#, &file(&f)]), "{manager:#?}");
    Ok(())
}

#[laravel::test]
async fn a_server_the_service_moved_away_from_loses_its_route(app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    let other = member(&f.owner, "worker-2", "worker", "node-w2").await?;
    let queue = laravel::queue::fake();
    app.put(format!("/services/{}", f.service.id))
        .acting_as(&f.owner)
        .json(json!({ "server_id": other.id }))
        .await
        .assert_redirect_to(format!("/services/{}", f.service.id));
    queue.assert_pushed::<SyncRoutes>();

    f.service = Service::find_or_fail(f.service.id).await?;
    let (manager, worker) = sync(&f, &f.worker).await?;
    for commands in [&manager, &worker] {
        assert!(used(commands, &[r#""rm""#, &file(&f)]), "{commands:#?}");
        assert!(!used(commands, &["tee"]), "{commands:#?}");
    }
    Ok(())
}

#[laravel::test]
async fn a_move_to_the_manager_keeps_the_file_already_there(_app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    update!(f.service {
        server_id: Some(f.manager.id),
    })
    .await?;
    let (manager, worker) = sync(&f, &f.worker).await?;
    assert!(used(&worker, &[r#""rm""#, &file(&f)]), "{worker:#?}");
    assert!(!used(&manager, &[r#""rm""#, &file(&f)]), "{manager:#?}");
    Ok(())
}

#[laravel::test]
async fn a_deleted_service_leaves_no_route_on_either_node(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    f.service.clone().delete().await?;
    let (manager, worker) = sync(&f, &f.worker).await?;
    for commands in [&manager, &worker] {
        assert!(used(commands, &[r#""rm""#, &file(&f)]), "{commands:#?}");
    }
    Ok(())
}
