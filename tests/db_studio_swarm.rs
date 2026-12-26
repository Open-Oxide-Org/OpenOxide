//! A Swarm database: its external port, and the studio following its task to the node that runs it.

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Project, Server, ServerStatus, ServerTransport, Service,
    ServiceKind, ServicePort, ServiceStatus, User,
};
use app::services::deploy::swarm::settings::{Context, EndpointPort, SwarmSettings};
use app::services::deploy::{apply_options, plan_deploy, studio_swarm_service, studio_target};
use app::services::log_files::{self, LogKind};
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Fixture {
    owner: User,
    manager: Server,
    worker: Server,
    service: Service,
}

async fn node(owner: &User, name: &str, role: &str, node_id: &str) -> laravel::Result<Server> {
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
        swarm_state: Some("active"),
        swarm_role: Some(role),
        swarm_node_id: Some(node_id),
        swarm_cluster_id: Some("c1"),
    })
    .await?;
    Ok(server)
}

/// A running libSQL database assigned to the manager of a manager and worker cluster.
async fn fixture() -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Swarmer",
        email: "studio-swarm@example.com",
        password: "password123",
    })
    .await?;
    let manager = node(&owner, "manager-1", "manager", "node-m1").await?;
    let mut worker = node(&owner, "worker-1", "worker", "node-w1").await?;
    update!(worker {
        swarm_manager_server_id: Some(manager.id),
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "data",
        slug: "studio-swarm",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(manager.id),
        name: "db",
        kind: ServiceKind::Database,
        db_kind: Some("libsql"),
        port: 8080,
    })
    .await?;
    update!(service {
        deploy_mode: DeployMode::Swarm,
        status: ServiceStatus::Running,
    })
    .await?;
    Ok(Fixture {
        owner,
        manager,
        worker,
        service,
    })
}

/// The ports a deployment of the database would publish.
fn published(service: &Service, rows: &[ServicePort]) -> Vec<EndpointPort> {
    let mut plan = plan_deploy(service, "", 1).unwrap();
    apply_options(&mut plan, service, rows, &[]).unwrap();
    let settings = &plan.swarm().unwrap().settings;
    settings
        .endpoint_spec
        .clone()
        .map(|spec| spec.ports)
        .unwrap_or_default()
}

fn pairs(ports: &[EndpointPort]) -> Vec<(Option<u16>, u16)> {
    ports
        .iter()
        .map(|port| (port.published_port, port.target_port))
        .collect()
}

#[laravel::test]
async fn a_swarm_database_publishes_its_external_ports(_app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    assert_eq!(pairs(&published(&f.service, &[])), []);

    update!(f.service {
        external_port: Some(18080),
        external_grpc_port: Some(15001),
        external_admin_port: Some(15000),
    })
    .await?;
    assert_eq!(
        pairs(&published(&f.service, &[])),
        [(Some(18080), 8080), (Some(15001), 5001), (Some(15000), 5000)],
    );
    assert_eq!(studio_swarm_service(&f.service), None);
    assert_eq!(studio_target(&f.service).unwrap().port, 18080);
    Ok(())
}

#[laravel::test]
async fn explicit_endpoint_settings_win_over_the_external_port(_app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    let explicit = json!({ "endpoint_spec": { "Ports": [{ "TargetPort": 8080, "PublishedPort": 28080 }] } });
    update!(f.service {
        external_port: Some(18080),
        swarm_settings: Some(explicit.to_string()),
    })
    .await?;

    assert_eq!(pairs(&published(&f.service, &[])), [(Some(28080), 8080)]);
    assert_eq!(studio_target(&f.service).unwrap().port, 28080);
    Ok(())
}

#[laravel::test]
async fn a_reserved_external_port_is_refused(_app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    update!(f.service {
        external_port: Some(443),
    })
    .await?;
    let settings = SwarmSettings {
        endpoint_spec: serde_json::from_value(json!({ "Ports": published(&f.service, &[]) }))?,
        ..SwarmSettings::default()
    };

    let refused = settings.validate(&Context {
        is_database: true,
        reserved_ports: Vec::new(),
    });

    assert!(format!("{refused:?}").contains("443 is reserved by the panel"));
    Ok(())
}

/// Answers for the cluster's manager; the database's one task runs on `host-w1`, if it runs at all.
fn reply(f: &Fixture, running: bool, payload: &str) -> String {
    let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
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
            node("node-m1", "manager", "host-m1"),
            node("node-w1", "worker", "host-w1")
        ])
        .to_string();
    }
    if running && has(&["service", "ps"]) {
        let name = format!("openoxide-svc-{}_app.1", f.service.id);
        return json!({ "ID": "t1", "Name": name, "Image": "libsql", "Node": "host-w1", "DesiredState": "Running",
            "CurrentState": "Running 2 seconds ago", "Error": "", "Ports": "" })
        .to_string();
    }
    String::new()
}

/// Runs `work` while the fake cluster answers.
async fn answering<T>(f: &Fixture, running: bool, work: impl IntoFuture<Output = T>) -> laravel::Result<T> {
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &reply(f, running, &command.payload)).await?;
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

fn query_url(service: &Service) -> String {
    format!("/services/{}/studio/query", service.id)
}

#[laravel::test]
async fn the_studio_connects_through_the_node_of_the_task(app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    let sqld = MockServer::start().await;
    let result = json!({ "cols": [{ "name": "id" }], "rows": [[{ "type": "integer", "value": "7" }]],
        "affected_row_count": 0 });
    let body = json!({ "results": [{ "type": "ok", "response": { "type": "execute", "result": result } }] });
    Mock::given(path("/v2/pipeline"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&sqld)
        .await;
    update!(f.service {
        external_port: Some(i32::from(sqld.address().port())),
    })
    .await?;
    // Only the worker may be reached without an agent, so an answer proves it was chosen.
    update!(f.worker {
        is_local: Some(true),
    })
    .await?;

    let request = app
        .post(query_url(&f.service))
        .acting_as(&f.owner)
        .json(json!({ "query": "SELECT 7" }));
    answering(&f, true, request)
        .await?
        .assert_ok()
        .assert_json_path("rows", json!([[7]]));
    Ok(())
}

#[laravel::test]
async fn the_studio_needs_the_agent_of_the_task_node(app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    update!(f.manager {
        is_local: Some(true),
    })
    .await?;

    let request = app
        .post(query_url(&f.service))
        .acting_as(&f.owner)
        .json(json!({ "query": "SELECT 1" }));
    answering(&f, true, request)
        .await?
        .assert_status(StatusCode::SERVICE_UNAVAILABLE)
        .assert_json_path("message", "The server's agent is not connected.");
    Ok(())
}

#[laravel::test]
async fn a_stopped_database_task_is_explained(app: Application) -> laravel::Result<()> {
    let f = fixture().await?;

    let request = app
        .post(query_url(&f.service))
        .acting_as(&f.owner)
        .json(json!({ "query": "SELECT 1" }));
    answering(&f, false, request)
        .await?
        .assert_status(StatusCode::CONFLICT)
        .assert_json_path(
            "message",
            "The database has no running task. Start it to browse its data.",
        );
    Ok(())
}

#[laravel::test]
async fn a_task_on_a_node_without_a_server_names_the_node(app: Application) -> laravel::Result<()> {
    let mut f = fixture().await?;
    update!(f.worker {
        swarm_node_id: Some("node-gone"),
    })
    .await?;

    let request = app
        .post(query_url(&f.service))
        .acting_as(&f.owner)
        .json(json!({ "query": "SELECT 1" }));
    answering(&f, true, request)
        .await?
        .assert_status(StatusCode::CONFLICT)
        .assert_json_path(
            "message",
            "The database runs on Swarm node host-w1, which is not a server of this panel. Add that server.",
        );
    Ok(())
}
