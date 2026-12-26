//! The database studio endpoints, against a stand-in `sqld` reached directly and through a real host.

mod support;

use std::sync::{Arc, Mutex};

use app::models::{DeployMode, Project, Server, ServerTransport, Service, ServiceKind, ServiceStatus, User};
use app::services::deploy::{
    container_address, studio_container, studio_swarm_service, studio_target, swarm_task_address,
};
use async_trait::async_trait;
use host_runner::db_studio::DbEngine;
use host_runner::service::HostConfig;
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::docker::{ContainerInspect, DockerCli};
use os::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use serde_json::{Value, json};
use support::{spawn_host, tunnel_listener, wait_until_live};
use tokio::sync::mpsc;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PASSWORD: &str = "s3cret-db-password";

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Studio",
        email: email,
        password: "password123",
    })
    .await
}

/// A running database service of `owner`, listening on `port` of the panel's own host or a remote one.
async fn database(owner: &User, db_kind: &str, port: u16, local: bool) -> laravel::Result<(Service, Server)> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.7",
        agent_token: Some("s3cret"),
    })
    .await?;
    update!(server {
        is_local: Some(local),
        transport: ServerTransport::Auto,
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "data",
        slug: "data",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "db",
        kind: ServiceKind::Database,
        db_kind: Some(db_kind),
        db_password_encrypted: Some(PASSWORD),
        port: i32::from(port),
    })
    .await?;
    update!(service {
        status: ServiceStatus::Running,
        external_port: Some(i32::from(port)),
    })
    .await?;
    Ok((service, server))
}

/// A `sqld` whose every statement returns two columns and `rows` rows.
async fn sqld(rows: usize) -> MockServer {
    let server = MockServer::start().await;
    let rows: Vec<Value> = (1..=rows)
        .map(|id| {
            json!([
                { "type": "text", "value": "users" },
                { "type": "text", "value": "table" },
                { "type": "integer", "value": id.to_string() },
            ])
        })
        .collect();
    let body = json!({ "results": [{ "type": "ok", "response": { "type": "execute", "result": {
        "cols": [{ "name": "name" }, { "name": "type" }, { "name": "id" }],
        "rows": rows,
        "affected_row_count": 0,
    } } }] });
    Mock::given(method("POST"))
        .and(path("/v2/pipeline"))
        // admin:s3cret-db-password
        .and(header("authorization", "Basic YWRtaW46czNjcmV0LWRiLXBhc3N3b3Jk"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    server
}

async fn requests(server: &MockServer) -> usize {
    server.received_requests().await.unwrap_or_default().len()
}

fn schema_url(service: &Service) -> String {
    format!("/services/{}/studio/schema", service.id)
}

fn query_url(service: &Service) -> String {
    format!("/services/{}/studio/query", service.id)
}

#[laravel::test]
async fn a_local_database_is_browsed_and_queried_directly(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let sqld = sqld(3).await;
    let (service, _) = database(&owner, "libsql", sqld.address().port(), true).await?;

    app.get(format!("{}?pattern=us&limit=2", schema_url(&service)))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("engine", "libsql")
        .assert_json_path("database", Value::Null)
        .assert_json_path("databases", json!([]))
        .assert_json_path("target_kind", "table")
        .assert_json_path(
            "items.0",
            json!({ "name": "users", "schema": null, "row_count": null, "type": "table" }),
        )
        .assert_json_path("cursor", "2")
        .assert_json_path("connected_via", "direct");

    let response = app
        .post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "SELECT * FROM users", "limit": 2 }))
        .await;
    response
        .assert_ok()
        .assert_json_path("engine", "libsql")
        .assert_json_path("columns", json!(["name", "type", "id"]))
        .assert_json_path("rows.0", json!(["users", "table", 1]))
        .assert_json_path("row_count", 2)
        .assert_json_path("truncated", true)
        .assert_json_path("affected_rows", Value::Null)
        .assert_json_path("notice", Value::Null);
    assert!(!response.text().contains(PASSWORD));
    Ok(())
}

#[laravel::test]
async fn writing_has_to_be_asked_for(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let sqld = sqld(1).await;
    let (service, _) = database(&owner, "libsql", sqld.address().port(), true).await?;

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "DELETE FROM users" }))
        .await
        .assert_status(StatusCode::FORBIDDEN)
        .assert_json_path(
            "message",
            "Read-only mode only runs SELECT, WITH, EXPLAIN, VALUES, PRAGMA statements.",
        );
    assert_eq!(requests(&sqld).await, 0);

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "DELETE FROM users", "read_only": false }))
        .await
        .assert_ok();
    assert_eq!(requests(&sqld).await, 1);
    Ok(())
}

#[laravel::test]
async fn a_script_runs_as_one_batch_that_stops_at_the_first_failure(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let sqld = MockServer::start().await;
    let rows = json!({ "cols": [{ "name": "id" }], "rows": [[{ "type": "integer", "value": "7" }]] });
    let written = json!({ "cols": [], "rows": [], "affected_row_count": 2 });
    let reply = |results: Value, errors: Value| {
        ResponseTemplate::new(200).set_body_json(json!({ "results": [{ "type": "ok", "response": {
            "type": "batch",
            "result": { "step_results": results, "step_errors": errors },
        } }] }))
    };
    Mock::given(path("/v2/pipeline"))
        .respond_with(reply(json!([written, rows]), json!([null, null])))
        .up_to_n_times(1)
        .mount(&sqld)
        .await;
    Mock::given(path("/v2/pipeline"))
        .respond_with(reply(
            json!([written, null]),
            json!([null, { "message": "no such table: t" }]),
        ))
        .mount(&sqld)
        .await;
    let (service, _) = database(&owner, "libsql", sqld.address().port(), true).await?;
    let body = json!({ "query": "DELETE FROM users; SELECT id FROM t;", "read_only": false });

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(body.clone())
        .await
        .assert_ok()
        .assert_json_path("columns", json!(["id"]))
        .assert_json_path("rows", json!([[7]]))
        .assert_json_path("affected_rows", 2)
        .assert_json_path("notice", "Executed 2 statements (showing result from statement 2).");
    let sent: Value = serde_json::from_slice(&sqld.received_requests().await.unwrap()[0].body)?;
    assert_eq!(
        sent["requests"][0]["batch"]["steps"][1],
        json!({ "stmt": { "sql": "SELECT id FROM t", "args": [] }, "condition": { "type": "ok", "step": 0 } }),
    );

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(body)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY)
        .assert_json_path(
            "message",
            "Statement 2 of 2 failed: no such table: t. The statements before it already ran.",
        );

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "SELECT 1; DELETE FROM users" }))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    assert_eq!(requests(&sqld).await, 2);
    Ok(())
}

#[laravel::test]
async fn a_database_that_cannot_be_selected_is_refused_before_connecting(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let sqld = sqld(1).await;
    let (service, _) = database(&owner, "libsql", sqld.address().port(), true).await?;

    app.get(format!("{}?database=other", schema_url(&service)))
        .acting_as(&owner)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "SELECT 1", "database": "other" }))
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY)
        .assert_json_path("message", "libSQL has a single database.");
    assert_eq!(requests(&sqld).await, 0);

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "SELECT 1", "database": "" }))
        .await
        .assert_ok();
    Ok(())
}

#[laravel::test]
async fn only_the_owner_reaches_a_database(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let stranger = user("stranger@example.com").await?;
    let sqld = sqld(1).await;
    let (service, _) = database(&owner, "libsql", sqld.address().port(), true).await?;
    let body = json!({ "query": "SELECT 1" });

    app.get(schema_url(&service))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    app.post(query_url(&service))
        .acting_as(&stranger)
        .json(body.clone())
        .await
        .assert_forbidden();
    app.post(query_url(&service)).json(body).await.assert_unauthorized();
    assert_eq!(requests(&sqld).await, 0);
    Ok(())
}

#[laravel::test]
async fn an_unreachable_or_stopped_database_is_explained(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let (mut service, mut server) = database(&owner, "postgres", 1, false).await?;
    let body = json!({ "query": "SELECT 1", "timeout_secs": 2 });

    app.post(query_url(&service))
        .acting_as(&owner)
        .json(body.clone())
        .await
        .assert_status(StatusCode::SERVICE_UNAVAILABLE)
        .assert_json_path("message", "The server's agent is not connected.");

    update!(server { is_local: Some(true) }).await?;
    let response = app.post(query_url(&service)).acting_as(&owner).json(body.clone()).await;
    response.assert_status(StatusCode::SERVICE_UNAVAILABLE);
    assert!(!response.text().contains(PASSWORD));

    update!(service {
        status: ServiceStatus::Stopped
    })
    .await?;
    app.post(query_url(&service))
        .acting_as(&owner)
        .json(body.clone())
        .await
        .assert_status(StatusCode::CONFLICT);

    update!(service {
        status: ServiceStatus::Running,
        kind: ServiceKind::App,
    })
    .await?;
    app.post(query_url(&service))
        .acting_as(&owner)
        .json(body)
        .await
        .assert_status(StatusCode::UNPROCESSABLE_ENTITY);
    Ok(())
}

#[laravel::test]
async fn a_connected_agent_runs_the_query_on_its_host(app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let sqld = sqld(1).await;
    // Remote, so only the agent can answer.
    let (service, server) = database(&owner, "libsql", sqld.address().port(), false).await?;
    let panel = tunnel_listener().await;
    let _host = spawn_host(
        panel,
        format!("{}.s3cret", server.id),
        "studio-1",
        HostConfig::default(),
    );
    wait_until_live(server.id).await;

    app.get(schema_url(&service))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("items.0.name", "users")
        .assert_json_path("cursor", Value::Null)
        .assert_json_path("connected_via", "agent");
    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "SELECT * FROM users" }))
        .await
        .assert_ok()
        .assert_json_path("rows", json!([["users", "table", 1]]))
        .assert_json_path("truncated", false);
    app.post(query_url(&service))
        .acting_as(&owner)
        .json(json!({ "query": "DROP TABLE users" }))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    Ok(())
}

#[laravel::test]
async fn the_target_follows_what_was_deployed(_app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let (mut service, _) = database(&owner, "postgres", 15432, true).await?;

    let target = studio_target(&service).unwrap();
    assert_eq!((target.engine, target.port), (DbEngine::Postgres, 15432));
    assert_eq!(target.user.as_deref(), Some("postgres"));
    assert_eq!(target.database.as_deref(), Some("postgres"));
    assert_eq!(target.password.as_deref(), Some(PASSWORD));

    update!(service {
        external_port: Some(25432),
        env_vars_encrypted: Some("POSTGRES_USER=app\nPOSTGRES_PASSWORD=from-env"),
    })
    .await?;
    let target = studio_target(&service).unwrap();
    assert_eq!(target.port, 25432);
    assert_eq!(target.database.as_deref(), Some("app"));
    assert_eq!(target.password.as_deref(), Some("from-env"));

    for (kind, engine) in [
        ("mysql", DbEngine::MySql),
        ("mariadb", DbEngine::MariaDb),
        ("mongodb", DbEngine::MongoDb),
        ("redis", DbEngine::Redis),
        ("libsql", DbEngine::LibSql),
    ] {
        update!(service { db_kind: Some(kind) }).await?;
        assert_eq!(studio_target(&service).unwrap().engine, engine);
    }
    Ok(())
}

#[laravel::test]
async fn an_unpublished_database_is_reached_at_its_container(_app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let (mut service, _) = database(&owner, "postgres", 15432, true).await?;

    assert_eq!(studio_container(&service), None);
    let published = studio_target(&service).unwrap();
    assert_eq!((published.host.as_str(), published.port), ("127.0.0.1", 15432));

    service.external_port = None;
    let container = format!("openoxide-svc-{}", service.id);
    assert_eq!(studio_container(&service), Some(container.clone()));
    let target = studio_target(&service).unwrap();
    assert_eq!((target.host, target.port), (container, 5432));
    Ok(())
}

#[laravel::test]
async fn a_container_address_prefers_the_deployment_network(_app: Application) -> laravel::Result<()> {
    let inspect = |settings: Value| -> ContainerInspect {
        serde_json::from_value(json!({ "NetworkSettings": settings })).unwrap()
    };

    let both = inspect(json!({ "Networks": {
        "backend": { "IPAddress": "172.30.0.2" },
        "openoxide": { "IPAddress": "172.19.0.5" },
    } }));
    assert_eq!(container_address(&both).as_deref(), Some("172.19.0.5"));

    // Databases deployed before they joined the network only sit on Docker's default bridge.
    let bridge = inspect(json!({ "IPAddress": "172.17.0.3", "Networks": { "bridge": { "IPAddress": "172.17.0.3" } } }));
    assert_eq!(container_address(&bridge).as_deref(), Some("172.17.0.3"));

    let stopped = inspect(json!({ "Networks": { "openoxide": { "IPAddress": "" } } }));
    assert_eq!(container_address(&stopped), None);
    Ok(())
}

/// A Docker host holding at most one Swarm task, attached to an overlay and, if given, the gateway bridge.
#[derive(Debug)]
struct SwarmHost {
    running: bool,
    gateway: Option<&'static str>,
    commands: Mutex<Vec<String>>,
}

#[async_trait]
impl AgentTransport for SwarmHost {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let line = request.args.join(" ");
        let reply = if line.starts_with("container ls") {
            self.running.then(|| json!({ "ID": "abc123" }))
        } else if line.starts_with("container inspect") {
            Some(json!([{ "Id": "abc123full", "NetworkSettings": { "Networks": {
                "openoxide-swarm": { "IPAddress": "10.0.1.3" },
            } } }]))
        } else {
            let containers = match self.gateway {
                Some(address) => json!({ "abc123full": { "IPv4Address": address } }),
                None => json!({}),
            };
            Some(json!([{ "Name": "docker_gwbridge", "Containers": containers }]))
        };
        if let Some(reply) = reply {
            let _ = output
                .send(ExecStreamEvent::Stdout(reply.to_string().into_bytes()))
                .await;
        }
        self.commands.lock().unwrap().push(line);
        Ok(0)
    }
}

async fn resolve_task(running: bool, gateway: Option<&'static str>) -> (Result<String, String>, Vec<String>) {
    let host = Arc::new(SwarmHost {
        running,
        gateway,
        commands: Mutex::default(),
    });
    let docker = DockerCli::from_executor(CommandExecutor::Agent(AgentExecutor::new(host.clone())));
    let address = swarm_task_address(&docker, "openoxide-svc-9_app").await;
    let commands = host.commands.lock().unwrap().clone();
    (address, commands)
}

#[laravel::test]
async fn a_swarm_database_uses_its_published_port_and_otherwise_its_task(_app: Application) -> laravel::Result<()> {
    let owner = user("studio@example.com").await?;
    let (mut service, _) = database(&owner, "mongodb", 27017, true).await?;
    let publishing = |target_port: u16| {
        json!({ "endpoint_spec": { "Ports": [{ "TargetPort": target_port, "PublishedPort": 37017 }] } }).to_string()
    };
    update!(service {
        deploy_mode: DeployMode::Swarm,
        swarm_settings: Some(publishing(27017)),
    })
    .await?;

    assert_eq!(studio_swarm_service(&service), None);
    let target = studio_target(&service).unwrap();
    assert_eq!((target.host.as_str(), target.port), ("127.0.0.1", 37017));

    let swarm_service = format!("openoxide-svc-{}_app", service.id);
    service.swarm_settings = None;
    let target = studio_target(&service).unwrap();
    assert_eq!((target.host.as_str(), target.port), ("127.0.0.1", 27017));

    service.external_port = None;
    // Publishing some other port does not lead to the database.
    for settings in [None, Some(publishing(8081))] {
        service.swarm_settings = settings;
        assert_eq!(studio_swarm_service(&service), Some(swarm_service.clone()));
        assert_eq!(studio_container(&service), None);
        let target = studio_target(&service).unwrap();
        assert_eq!((target.host, target.port), (swarm_service.clone(), 27017));
    }

    for (kind, port) in [("postgres", 5432), ("mysql", 3306), ("mariadb", 3306), ("redis", 6379)] {
        service.db_kind = Some(kind.into());
        assert_eq!(studio_target(&service).unwrap().port, port);
    }
    Ok(())
}

#[laravel::test]
async fn an_unpublished_swarm_task_is_reached_through_the_gateway_bridge(_app: Application) -> laravel::Result<()> {
    let (address, commands) = resolve_task(true, Some("172.18.0.3/16")).await;
    assert_eq!(address.as_deref(), Ok("172.18.0.3"));
    assert!(commands[0].contains("label=com.docker.swarm.service.name=openoxide-svc-9_app"));
    assert!(commands[0].contains("status=running"));

    // The overlay address is not reachable from the host, so it is never offered.
    let (address, _) = resolve_task(true, None).await;
    assert_eq!(
        address.unwrap_err(),
        "The database container has no address its server can reach."
    );

    let (address, commands) = resolve_task(false, None).await;
    assert!(address.unwrap_err().contains("runs on another Swarm node"));
    assert_eq!(commands.len(), 1);
    Ok(())
}
