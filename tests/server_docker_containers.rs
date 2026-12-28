//! The Docker tab's container endpoints, answered by a fake agent. No Docker runs.

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, AuditLog, Project, Server, Service, User, Workspace, WorkspaceRole,
};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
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

#[derive(Clone, Default)]
struct Container {
    id: &'static str,
    name: String,
    state: &'static str,
    service_label: String,
    stack: &'static str,
    swarm_task: &'static str,
}

fn container(id: &'static str, name: impl Into<String>) -> Container {
    Container {
        id,
        name: name.into(),
        state: "running",
        ..Container::default()
    }
}

impl Container {
    fn row(&self) -> String {
        json!({
            "id": self.id,
            "name": format!("/{}", self.name),
            "state": self.state,
            "health": "",
            "image": "nginx:alpine",
            "started_at": "2026-12-07T10:00:00Z",
            "ports": { "80/tcp": [{ "HostIp": "0.0.0.0", "HostPort": "8080" }], "443/tcp": null },
            "service_label": self.service_label,
            "project": "",
            "working_dir": "",
            "stack": self.stack,
            "swarm_task": self.swarm_task,
        })
        .to_string()
    }
}

/// A host holding `containers`: lists and inspects them, and accepts every change.
fn host(containers: Vec<Container>) -> impl Fn(&[String]) -> Reply {
    move |args| {
        let output = match args[1].as_str() {
            "ls" => containers
                .iter()
                .map(|container| format!("{}\n", container.id))
                .collect(),
            "inspect" => containers
                .iter()
                .filter(|container| args.iter().any(|arg| arg == container.id || *arg == container.name))
                .map(|container| container.row() + "\n")
                .collect(),
            _ => String::new(),
        };
        (true, output)
    }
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

async fn audits() -> laravel::Result<Vec<(String, String)>> {
    Ok(AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server."))
        .map(|log| (log.action, log.metadata.unwrap_or_default()))
        .collect())
}

#[laravel::test]
async fn members_and_outsiders_reach_no_docker_endpoint(app: Application) -> laravel::Result<()> {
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
        for path in [
            "/containers",
            "/containers/web",
            "/containers/web/logs",
            "/container-stats",
            "/images",
            "/images/abc",
            "/images/prunes",
            "/volumes",
            "/volumes/data",
            "/volumes/prunes",
            "/usage",
            "/networks",
            "/networks/abc",
            "/networks/prunes",
        ] {
            app.get(url(&server, path)).acting_as(user).await.assert_forbidden();
        }
        for (path, body) in [
            ("/containers/web/operations", json!({ "operation": "stop" })),
            ("/containers/web/terminal", json!({ "cols": 80, "rows": 24 })),
            ("/images", json!({ "reference": "nginx" })),
            ("/volumes", json!({ "name": "data" })),
            (
                "/networks",
                json!({ "name": "net", "driver": "bridge", "internal": false, "attachable": false }),
            ),
            ("/images/prunes", json!({ "ids": ["a"] })),
            ("/volumes/prunes", json!({ "ids": ["a"] })),
            ("/networks/prunes", json!({ "ids": ["a"] })),
            ("/networks/abc/connections", json!({ "container": "web" })),
        ] {
            app.post(url(&server, path))
                .acting_as(user)
                .json(body)
                .await
                .assert_forbidden();
        }
        for path in [
            "/containers/web",
            "/images/abc",
            "/volumes/data",
            "/networks/abc",
            "/networks/abc/connections/web",
        ] {
            app.delete(url(&server, path)).acting_as(user).await.assert_forbidden();
        }
    }
    assert!(audits().await?.is_empty());
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn admins_reach_the_tab(app: Application) -> laravel::Result<()> {
    let (owner, mut server) = scene().await?;
    let mut admin = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&admin, WorkspaceRole::Admin).await?;
    update!(admin {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;

    let (response, _) = served(app.get(url(&server, "/containers")).acting_as(&admin), host(Vec::new())).await;
    response.assert_ok().assert_json_path("report.items", json!([]));

    Ok(())
}

#[laravel::test]
async fn every_container_is_listed_with_its_owner(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let service = service_on(&owner, &server, "shop").await?;
    let elsewhere = service_on(&owner, &server_of(&owner, "other").await?, "away").await?;
    let containers = vec![
        Container {
            service_label: service.id.to_string(),
            ..container("aaa1", "shop-web")
        },
        container("aaa2", format!("{}_foo", elsewhere.id)),
        Container {
            service_label: "999999".into(),
            state: "exited",
            ..container("aaa3", "999999")
        },
        container("aaa4", "openoxide-traefik"),
        Container {
            stack: "openoxide-panel",
            ..container("aaa5", "openoxide-panel_panel.1.x")
        },
        Container {
            swarm_task: "task1",
            ..container("aaa6", "their_app.1.x")
        },
    ];

    let (response, _) = served(app.get(url(&server, "/containers")).acting_as(&owner), host(containers)).await;
    let listed = response.assert_ok().json();
    let items = listed["report"]["items"].as_array().unwrap();
    let owners: Vec<&str> = items
        .iter()
        .map(|item| item["owner"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        owners,
        ["service", "external", "orphan", "system", "system", "external"]
    );
    assert_eq!(
        items[0]["owner"],
        json!({ "kind": "service", "id": service.id, "name": "shop" })
    );
    let locked: Vec<bool> = items.iter().map(|item| !item["locked"].is_null()).collect();
    assert_eq!(locked, [false, false, false, true, true, true]);
    assert_eq!(items[0]["name"], "shop-web");
    assert_eq!(items[0]["ports"], json!(["443/tcp", "0.0.0.0:8080->80/tcp"]));
    assert_eq!(items[0]["health"], Value::Null);
    assert_eq!(items[0]["started_at"], "2026-12-07T10:00:00Z");
    assert_eq!(items[2]["started_at"], Value::Null);

    Ok(())
}

#[laravel::test]
async fn containers_are_inspected_a_hundred_at_a_time(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let containers = (0..230)
        .map(|index| {
            let id: &'static str = Box::leak(format!("cid{index:03}").into_boxed_str());
            container(id, format!("app-{index}"))
        })
        .collect();

    let (response, ran) = served(app.get(url(&server, "/containers")).acting_as(&owner), host(containers)).await;

    let listed = response.assert_ok().json();
    assert_eq!(listed["report"]["items"].as_array().map(Vec::len), Some(230));
    let inspected: Vec<usize> = ran
        .iter()
        .filter(|args| args[1] == "inspect")
        .map(|args| args.iter().filter(|arg| arg.starts_with("cid")).count())
        .collect();
    assert_eq!(inspected, [100, 100, 30]);

    Ok(())
}

#[laravel::test]
async fn a_name_that_reads_as_a_flag_never_reaches_the_host(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    app.delete(url(&server, "/containers/--force"))
        .acting_as(&owner)
        .await
        .assert_status(422);
    app.post(url(&server, "/containers/-a/operations"))
        .acting_as(&owner)
        .json(json!({ "operation": "stop" }))
        .await
        .assert_status(422);
    app.get(url(&server, "/containers/-f/logs"))
        .acting_as(&owner)
        .await
        .assert_status(422);
    app.get(url(&server, "/containers/--help"))
        .acting_as(&owner)
        .await
        .assert_status(422);
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn a_service_container_is_changed_directly_and_audited(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let service = service_on(&owner, &server, "shop").await?;
    let web = Container {
        service_label: service.id.to_string(),
        ..container("aaa1", "shop-web")
    };

    let (response, ran) = served(
        app.post(url(&server, "/containers/aaa1/operations"))
            .acting_as(&owner)
            .json(json!({ "operation": "stop" })),
        host(vec![web.clone()]),
    )
    .await;
    response.assert_ok().assert_json_path("message", "Stopped shop-web.");
    assert_eq!(ran.last().unwrap(), &["container", "stop", "aaa1"]);

    let (response, ran) = served(
        app.delete(url(&server, "/containers/aaa1?force=true&volumes=true"))
            .acting_as(&owner),
        host(vec![web]),
    )
    .await;
    response.assert_ok();
    assert_eq!(
        ran.last().unwrap(),
        &["container", "rm", "--force", "--volumes", "aaa1"]
    );

    let audits = audits().await?;
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[0].0, "server.docker_container_stopped");
    assert_eq!(audits[1].0, "server.docker_container_removed");
    assert!(
        audits
            .iter()
            .all(|(_, detail)| detail.contains("shop-web") && !detail.contains("failed"))
    );

    Ok(())
}

#[laravel::test]
async fn the_panels_own_containers_are_refused_and_the_attempt_recorded(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let traefik = container("aaa4", "openoxide-traefik");

    for operation in ["start", "stop", "restart", "pause", "unpause", "kill"] {
        let (response, ran) = served(
            app.post(url(&server, "/containers/aaa4/operations"))
                .acting_as(&owner)
                .json(json!({ "operation": operation })),
            host(vec![traefik.clone()]),
        )
        .await;
        response
            .assert_status(409)
            .assert_json_path("code", "protected_resource");
        assert!(ran.iter().all(|args| args[1] == "inspect"));
    }
    // By name too: protection follows what Docker reports, not how it was asked for.
    let (response, ran) = served(
        app.delete(url(&server, "/containers/openoxide-traefik?force=true"))
            .acting_as(&owner),
        host(vec![traefik]),
    )
    .await;
    response.assert_status(409);
    assert!(ran.iter().all(|args| args[1] == "inspect"));

    let audits = audits().await?;
    assert_eq!(audits.len(), 7);
    assert!(audits.iter().all(|(_, detail)| detail.contains("failed")));

    Ok(())
}

#[laravel::test]
async fn a_change_docker_refuses_is_recorded_as_failed(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let inspect = host(vec![container("aaa1", "web")]);

    let (response, _) = served(
        app.post(url(&server, "/containers/aaa1/operations"))
            .acting_as(&owner)
            .json(json!({ "operation": "unpause" })),
        |args| match args[1].as_str() {
            "unpause" => (false, "Error response from daemon: Container aaa1 is not paused".into()),
            _ => inspect(args),
        },
    )
    .await;

    response.assert_status(409).assert_json_path("code", "docker_refused");
    let audits = audits().await?;
    assert_eq!(audits[0].0, "server.docker_container_unpaused");
    assert!(audits[0].1.contains("failed"));

    Ok(())
}

#[laravel::test]
async fn a_terminal_that_cannot_open_is_recorded(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    let (response, _) = served(
        app.post(url(&server, "/containers/aaa1/terminal"))
            .acting_as(&owner)
            .json(json!({ "cols": 80, "rows": 24 })),
        host(vec![container("aaa1", "web")]),
    )
    .await;

    response.assert_status(502).assert_json_path("code", "terminal_failed");
    let audits = audits().await?;
    assert_eq!(audits[0].0, "server.docker_terminal_opened");
    assert!(audits[0].1.contains(r#""mode":"container""#), "{}", audits[0].1);
    assert!(audits[0].1.contains(r#""container":"web""#) && audits[0].1.contains(r#""error""#));

    Ok(())
}

#[laravel::test]
async fn logs_are_capped_and_both_streams_are_put_in_order(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    let (response, ran) = served(
        app.get(url(&server, "/containers/web/logs?tail=999999"))
            .acting_as(&owner),
        |_| {
            (
                true,
                "2026-12-07T10:00:02.000000000Z second\n2026-12-07T10:00:01.000000000Z first\n".into(),
            )
        },
    )
    .await;

    response.assert_ok().assert_json_path(
        "report.logs",
        "2026-12-07T10:00:01.000000000Z first\n2026-12-07T10:00:02.000000000Z second",
    );
    assert!(ran[0].windows(2).any(|pair| pair == ["--tail", "2000"]));

    Ok(())
}

#[laravel::test]
async fn inspect_hides_every_environment_value(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    let (response, _) = served(app.get(url(&server, "/containers/web")).acting_as(&owner), |_| {
        let report = json!([{ "Id": "aaa1", "Config": { "Env": ["DB_PASSWORD=hunter2=x", "FLAG"] } }]);
        (true, report.to_string())
    })
    .await;

    response
        .assert_ok()
        .assert_json_path("Config.Env", json!(["DB_PASSWORD=********", "FLAG"]));

    Ok(())
}

#[laravel::test]
async fn usage_is_reported_under_whole_ids_with_the_configured_limit(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    let (response, _) = served(app.get(url(&server, "/container-stats")).acting_as(&owner), |args| {
        let output = match args[1].as_str() {
            "ls" => "abc123\n".into(),
            "inspect" => "abc123def456|0\n".into(),
            _ => json!({ "ID": "abc123", "CPUPerc": "1.50%", "MemUsage": "10MiB / 1GiB" }).to_string(),
        };
        (true, output)
    })
    .await;

    response.assert_ok().assert_json_path(
        "report.items",
        json!([{ "id": "abc123def456", "cpu_percent": 1.5, "mem_used": 10_485_760, "mem_limit": 0 }]),
    );

    Ok(())
}
