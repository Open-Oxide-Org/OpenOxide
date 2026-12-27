//! The Docker tab's Swarm segment, answered by a fake agent. No Docker runs.

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Project, Server, Service, User, Workspace, WorkspaceRole,
};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

/// What the fake agent says to one `docker` command.
type Reply = (bool, String);

/// Answers every command `reply` is asked about until the request finishes, keeping each command.
async fn answer(ran: &mut Vec<Vec<String>>, reply: impl Fn(&[String]) -> Reply) -> laravel::Result<()> {
    loop {
        let pending = AgentCommand::query()
            .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
            .get()
            .await?;
        for mut command in pending {
            let payload: Value = serde_json::from_str(&command.payload)?;
            let args = arguments(&payload);
            let (succeeded, output) = reply(&args);
            ran.push(args);
            let log_path = LogKind::AgentCommand.path(command.id);
            log_files::write(&log_path, &output).await?;
            update!(command {
                status: if succeeded {
                    AgentCommandStatus::Succeeded
                } else {
                    AgentCommandStatus::Failed
                },
                exit_code: Some(if succeeded { 0 } else { 1 }),
                log_path: Some(log_path.as_str()),
                finished_at: Some(laravel::now()),
            })
            .await?;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

fn arguments(payload: &Value) -> Vec<String> {
    match payload {
        Value::Object(fields) => match fields.get("args") {
            Some(args) => serde_json::from_value(args.clone()).unwrap_or_default(),
            None => fields
                .values()
                .map(arguments)
                .find(|args| !args.is_empty())
                .unwrap_or_default(),
        },
        _ => Vec::new(),
    }
}

async fn served(
    request: impl IntoFuture<Output = TestResponse>,
    reply: impl Fn(&[String]) -> Reply,
) -> (TestResponse, Vec<Vec<String>>) {
    let mut ran = Vec::new();
    let response = tokio::select! {
        response = request.into_future() => response,
        stopped = answer(&mut ran, reply) => panic!("the fake agent stopped: {stopped:?}"),
    };
    (response, ran)
}

async fn server_of(owner: &User, name: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: "10.0.0.14",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    Ok(server)
}

async fn scene() -> laravel::Result<(User, Server)> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner, "edge").await?;
    Ok((owner, server))
}

async fn service_on(owner: &User, server: &Server, name: &str) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: owner.id,
        name: name,
        slug: name,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: name,
    })
    .await?;
    update!(service {
        server_id: Some(server.id),
    })
    .await?;
    Ok(service)
}

fn url(server: &Server, suffix: &str) -> String {
    format!("/servers/{}/docker{suffix}", server.id)
}

fn lines(rows: &[Value]) -> String {
    rows.iter().map(|row| row.to_string() + "\n").collect()
}

/// A node in `state` whose lists hold what is given.
#[derive(Default)]
struct Host {
    state: &'static str,
    manager: bool,
    nodes: Vec<Value>,
    services: Vec<Value>,
    tasks: Vec<Value>,
    logs: String,
}

impl Host {
    fn reply(&self) -> impl Fn(&[String]) -> Reply + '_ {
        move |args| {
            let output = match (args[0].as_str(), args[1].as_str()) {
                ("info", _) => json!({ "LocalNodeState": self.state, "ControlAvailable": self.manager }).to_string(),
                ("node", "ls") => lines(&self.nodes),
                ("service", "ls") => lines(&self.services),
                ("service", "ps") => lines(&self.tasks),
                ("service", "logs") => self.logs.clone(),
                _ => return (false, format!("unexpected command {args:?}")),
            };
            (true, output)
        }
    }
}

fn swarm_service(name: &str, mode: &str) -> Value {
    json!({
        "ID": format!("id-{name}"), "Name": name, "Image": "nginx:alpine",
        "Mode": mode, "Replicas": "1/1", "Ports": "*:8080->80/tcp",
    })
}

const ENDPOINTS: [&str; 3] = ["/swarm", "/swarm/services/web/tasks", "/swarm/services/web/logs"];

#[laravel::test]
async fn members_and_outsiders_reach_no_swarm_endpoint(app: Application) -> laravel::Result<()> {
    let (owner, mut server) = scene().await?;
    let mut member = User::factory().create().await?;
    let outsider = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;

    for user in [&member, &outsider] {
        for path in ENDPOINTS {
            app.get(url(&server, path)).acting_as(user).await.assert_forbidden();
        }
    }
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn a_service_that_reads_as_a_flag_never_reaches_the_host(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    for path in ["/swarm/services/--help/tasks", "/swarm/services/-f/logs"] {
        app.get(url(&server, path)).acting_as(&owner).await.assert_status(422);
    }
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn a_server_outside_a_swarm_is_reported_inactive(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        state: "inactive",
        ..Host::default()
    };

    let (response, ran) = served(app.get(url(&server, "/swarm")).acting_as(&owner), host.reply()).await;

    response.assert_ok().assert_json_path(
        "report",
        json!({ "active": false, "is_manager": false, "nodes": [], "services": [] }),
    );
    assert_eq!(ran.len(), 1);

    Ok(())
}

#[laravel::test]
async fn a_worker_lists_nothing(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        state: "active",
        ..Host::default()
    };

    let (response, ran) = served(app.get(url(&server, "/swarm")).acting_as(&owner), host.reply()).await;

    response.assert_ok().assert_json_path(
        "report",
        json!({ "active": true, "is_manager": false, "nodes": [], "services": [] }),
    );
    assert_eq!(ran.len(), 1);

    Ok(())
}

#[laravel::test]
async fn a_locked_node_is_not_offered_as_inactive(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        state: "locked",
        ..Host::default()
    };

    let (response, _) = served(app.get(url(&server, "/swarm")).acting_as(&owner), host.reply()).await;

    response.assert_ok().assert_json_path("state", "unavailable");

    Ok(())
}

#[laravel::test]
async fn a_manager_lists_nodes_and_services_with_their_owners(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let service = service_on(&owner, &server, "shop").await?;
    let owned = format!("openoxide-svc-{}_web", service.id);
    let host = Host {
        state: "active",
        manager: true,
        nodes: vec![
            json!({
                "ID": "n1", "Hostname": "edge", "Status": "Ready", "Availability": "Active",
                "ManagerStatus": "Leader", "EngineVersion": "28.0.1",
            }),
            json!({
                "ID": "n2", "Hostname": "spare", "Status": "Down", "Availability": "Drain",
                "ManagerStatus": "", "EngineVersion": "",
            }),
        ],
        services: vec![
            swarm_service(&owned, "replicated"),
            swarm_service("openoxide-traefik_traefik", "global"),
            swarm_service("openoxide-svc-999999_web", "replicated"),
            swarm_service("whoami", "replicated"),
        ],
        ..Host::default()
    };

    let (response, _) = served(app.get(url(&server, "/swarm")).acting_as(&owner), host.reply()).await;

    response
        .assert_ok()
        .assert_json_path("report.is_manager", true)
        .assert_json_path(
            "report.nodes.0",
            json!({
                "id": "n1", "hostname": "edge", "role": "manager", "status": "Ready",
                "availability": "Active", "manager_status": "Leader", "engine_version": "28.0.1",
            }),
        )
        .assert_json_path("report.nodes.1.role", "worker")
        .assert_json_path("report.nodes.1.manager_status", Value::Null)
        .assert_json_path("report.nodes.1.engine_version", Value::Null)
        .assert_json_path(
            "report.services.0.owner",
            json!({ "kind": "service", "id": service.id, "name": "shop" }),
        )
        .assert_json_path("report.services.0.replicas", "1/1")
        .assert_json_path("report.services.0.ports", "*:8080->80/tcp")
        .assert_json_path("report.services.1.owner", json!({ "kind": "system" }))
        .assert_json_path("report.services.1.replicas", "global")
        .assert_json_path("report.services.2.owner", json!({ "kind": "external" }))
        .assert_json_path("report.services.3.owner", json!({ "kind": "external" }));

    Ok(())
}

#[laravel::test]
async fn tasks_are_listed_with_their_errors(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        tasks: vec![
            json!({
                "ID": "t1", "Name": "web.1", "Image": "nginx:alpine@sha256:abc", "Node": "edge",
                "DesiredState": "Running", "CurrentState": "Running 2 minutes ago", "Error": "", "Ports": "",
            }),
            json!({
                "ID": "t2", "Name": "\\_ web.1", "Image": "nginx:alpine", "Node": "edge",
                "DesiredState": "Shutdown", "CurrentState": "Failed 3 minutes ago",
                "Error": "\"task: non-zero exit (1)\"", "Ports": "",
            }),
        ],
        ..Host::default()
    };

    let request = app.get(url(&server, "/swarm/services/web/tasks")).acting_as(&owner);
    let (response, ran) = served(request, host.reply()).await;

    response
        .assert_ok()
        .assert_json_path("report.items.0.image", "nginx:alpine")
        .assert_json_path("report.items.0.error", Value::Null)
        .assert_json_path("report.items.0.current_state", "Running 2 minutes ago")
        .assert_json_path("report.items.1.desired_state", "Shutdown")
        .assert_json_path("report.items.1.error", "\"task: non-zero exit (1)\"");
    assert!(ran[0].iter().any(|arg| arg == "--no-trunc"));

    Ok(())
}

#[laravel::test]
async fn logs_are_capped_and_put_in_order(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        logs: "2026-12-27T10:00:02Z web.2 | second\n2026-12-27T10:00:01Z web.1 | first\n".into(),
        ..Host::default()
    };

    let request = app
        .get(url(&server, "/swarm/services/web/logs?tail=999999"))
        .acting_as(&owner);
    let (response, ran) = served(request, host.reply()).await;

    response.assert_ok().assert_json_path(
        "report.logs",
        "2026-12-27T10:00:01Z web.1 | first\n2026-12-27T10:00:02Z web.2 | second",
    );
    assert!(ran[0].windows(2).any(|pair| pair == ["--tail", "2000"]));

    Ok(())
}

#[laravel::test]
async fn one_tasks_logs_are_read_by_its_id(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        logs: "2026-12-27T10:00:01Z web.1 | only\n".into(),
        ..Host::default()
    };

    let request = app
        .get(url(&server, "/swarm/services/web/logs?task=t1abc"))
        .acting_as(&owner);
    let (response, ran) = served(request, host.reply()).await;

    response
        .assert_ok()
        .assert_json_path("report.logs", "2026-12-27T10:00:01Z web.1 | only");
    assert_eq!(ran[0].last().map(String::as_str), Some("t1abc"));
    app.get(url(&server, "/swarm/services/web/logs?task=--follow"))
        .acting_as(&owner)
        .await
        .assert_status(422);

    Ok(())
}
