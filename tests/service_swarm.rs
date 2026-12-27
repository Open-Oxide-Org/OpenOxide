//! The Swarm settings, scale and rollback endpoints: who may call them, what they refuse before
//! reaching Docker, and the shape of validation errors the settings sheet renders per field.

use app::jobs::RunWorkflow;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Deployment, Project, Server, ServerStatus,
    ServerTransport, Service, ServiceKind, ServiceMount, ServiceStatus, SwarmSnapshot, SwarmTarget, User, Workflow,
    WorkflowRun, WorkflowRunStatus, WorkflowTriggerKind,
};
use app::services::log_files::{self, LogKind};
use app::services::swarm::{PlacementTarget, SwarmNode, SwarmOverview};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::{broadcast, queue};
use serde_json::json;
use workflow::{WorkflowGraph, WorkflowTrigger};

struct Fixture {
    owner: User,
    stranger: User,
    service: Service,
}

async fn fixture(kind: ServiceKind, mode: DeployMode) -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Owner",
        email: "svc-swarm-owner@example.com",
        password: "password123",
    })
    .await?;
    let stranger = create!(User {
        name: "Stranger",
        email: "svc-swarm-stranger@example.com",
        password: "password123",
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "p",
        slug: "svc-swarm",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: "web",
        kind: kind,
        port: 8080,
    })
    .await?;
    update!(service { deploy_mode: mode }).await?;

    Ok(Fixture {
        owner,
        stranger,
        service,
    })
}

async fn server_in_swarm(owner: &User, role: Option<&str>) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.7",
    })
    .await?;
    update!(server {
        swarm_role: role,
        swarm_state: role.map(|_| "active"),
    })
    .await?;
    // Choosing Swarm asks a manager whether it answers, so managers get an agent.
    if role == Some("manager") {
        update!(server {
            transport: ServerTransport::Agent,
            status: ServerStatus::Online,
            agent_status: AgentStatus::Connected,
            last_heartbeat_at: Some(laravel::now()),
            agent_arch: Some("x86_64"),
        })
        .await?;
    }
    Ok(server)
}

/// Runs `work` while standing in for the agent of a healthy manager.
async fn answered<T>(work: impl Future<Output = T>) -> laravel::Result<T> {
    answered_with(None, work).await
}

/// As `answered`, with the manager also listing `stack_service` as part of every stack.
async fn answered_with<T>(stack_service: Option<&str>, work: impl Future<Output = T>) -> laravel::Result<T> {
    let answer = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let has = |word: &str| command.payload.contains(&format!("\"{word}\""));
                let output = if has("info") {
                    r#"{"LocalNodeState":"active","ControlAvailable":true,"NodeID":"node-m1"}"#
                } else if has("stack") && has("services") {
                    stack_service.unwrap_or_default()
                } else {
                    ""
                };
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, output).await?;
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
        result = work => Ok(result),
        stopped = answer => {
            stopped?;
            unreachable!()
        }
    }
}

#[laravel::test]
async fn swarm_endpoints_need_a_session(app: Application) {
    app.get("/services/1/swarm").await.assert_redirect_to("/login");
    app.get("/services/1/swarm/tasks").await.assert_redirect_to("/login");
    app.put("/services/1/swarm").json(json!({})).await.assert_unauthorized();
    app.patch("/services/1/swarm/placement")
        .json(json!(null))
        .await
        .assert_unauthorized();
    app.post("/services/1/scalings")
        .json(json!({ "replicas": 2 }))
        .await
        .assert_unauthorized();
    app.post("/services/1/swarm/rollbacks")
        .json(json!({}))
        .await
        .assert_unauthorized();
}

#[laravel::test]
async fn another_users_service_is_off_limits(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let base = format!("/services/{}", f.service.id);

    app.get(format!("{base}/swarm"))
        .acting_as(&f.stranger)
        .await
        .assert_forbidden();
    app.put(format!("{base}/swarm"))
        .acting_as(&f.stranger)
        .json(json!({ "settings": {} }))
        .await
        .assert_forbidden();
    app.patch(format!("{base}/swarm/placement"))
        .acting_as(&f.stranger)
        .json(json!(null))
        .await
        .assert_forbidden();
    app.post(format!("{base}/scalings"))
        .acting_as(&f.stranger)
        .json(json!({ "replicas": 2 }))
        .await
        .assert_forbidden();
    app.get(format!("{base}/swarm/tasks"))
        .acting_as(&f.stranger)
        .await
        .assert_forbidden();
    app.post(format!("{base}/swarm/rollbacks"))
        .acting_as(&f.stranger)
        .json(json!({}))
        .await
        .assert_forbidden();
    Ok(())
}

#[laravel::test]
async fn a_standalone_service_has_no_swarm_settings_to_change(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Standalone).await?;
    let base = format!("/services/{}", f.service.id);

    app.put(format!("{base}/swarm"))
        .acting_as(&f.owner)
        .json(json!({ "settings": {} }))
        .await
        .assert_conflict();
    app.post(format!("{base}/scalings"))
        .acting_as(&f.owner)
        .json(json!({ "replicas": 2 }))
        .await
        .assert_conflict();
    let shown = app.get(format!("{base}/swarm")).acting_as(&f.owner).await;
    shown.assert_ok();
    assert_eq!(shown.json()["deploy_mode"], "standalone");
    Ok(())
}

#[laravel::test]
async fn invalid_settings_are_rejected_per_field_and_valid_ones_are_kept(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let url = format!("/services/{}/swarm", f.service.id);

    let rejected = app
        .put(&url)
        .acting_as(&f.owner)
        .json(json!({ "settings": { "placement": { "Constraints": ["not a constraint"] } } }))
        .await;
    rejected.assert_unprocessable();
    let body = rejected.json();
    let fields = body["errors"].as_object().expect("errors keyed by field");
    assert!(fields.keys().any(|key| key.starts_with("placement")), "{body}");

    let unknown = app
        .put(&url)
        .acting_as(&f.owner)
        .json(json!({ "settings": { "nope": 1 } }))
        .await;
    unknown.assert_unprocessable();

    let saved = app
        .put(&url)
        .acting_as(&f.owner)
        .json(json!({ "settings": {
            "mode": { "Replicated": { "Replicas": 3 } },
            "update_config": { "Order": "stop-first" },
        } }))
        .await;
    saved.assert_ok();
    assert_eq!(saved.json()["settings"]["update_config"]["Order"], "stop-first");
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(
        service.swarm().unwrap().update_config.unwrap().order.as_deref(),
        Some("stop-first")
    );
    Ok(())
}

#[laravel::test]
async fn one_section_is_replaced_or_cleared_without_touching_the_rest(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let base = format!("/services/{}/swarm", f.service.id);
    app.put(&base)
        .acting_as(&f.owner)
        .json(json!({ "settings": { "labels": { "team": "a" } } }))
        .await
        .assert_ok();

    let replaced = app
        .patch(format!("{base}/restart_policy"))
        .acting_as(&f.owner)
        .json(json!({ "Condition": "on-failure", "MaxAttempts": 3 }))
        .await;
    replaced.assert_ok();
    let view = replaced.json();
    assert_eq!(view["settings"]["restart_policy"]["MaxAttempts"], 3);
    assert_eq!(view["settings"]["labels"]["team"], "a");

    let cleared = app
        .patch(format!("{base}/restart_policy"))
        .acting_as(&f.owner)
        .json(json!(null))
        .await;
    cleared.assert_ok();
    assert!(cleared.json()["settings"]["restart_policy"].is_null());

    app.patch(format!("{base}/not_a_section"))
        .acting_as(&f.owner)
        .json(json!({}))
        .await
        .assert_not_found();
    // MaxAttempts only makes sense for on-failure.
    app.patch(format!("{base}/restart_policy"))
        .acting_as(&f.owner)
        .json(json!({ "Condition": "any", "MaxAttempts": 3 }))
        .await
        .assert_unprocessable();
    Ok(())
}

#[laravel::test]
async fn databases_stay_on_one_replica_and_scaling_is_bounded(app: Application) -> laravel::Result<()> {
    let db = fixture(ServiceKind::Database, DeployMode::Swarm).await?;
    let scale = format!("/services/{}/scalings", db.service.id);

    app.post(&scale)
        .acting_as(&db.owner)
        .json(json!({ "replicas": 2 }))
        .await
        .assert_unprocessable();
    app.post(&scale)
        .acting_as(&db.owner)
        .json(json!({ "replicas": 5000 }))
        .await
        .assert_unprocessable();

    // The other two ways to set a count refuse it as well, naming the field and the reason.
    let advanced = app
        .put(format!("/services/{}/swarm", db.service.id))
        .acting_as(&db.owner)
        .json(json!({ "settings": { "mode": { "Replicated": { "Replicas": 2 } } } }))
        .await;
    advanced.assert_unprocessable();
    let message = advanced.json()["errors"]["mode.Replicated.Replicas"][0].to_string();
    assert!(message.contains("one data directory"), "{message}");
    app.patch(format!("/services/{}", db.service.id))
        .acting_as(&db.owner)
        .json(json!({ "replicas": 2 }))
        .await
        .assert_unprocessable();
    assert_eq!(Service::find_or_fail(db.service.id).await?.replicas, 1);
    Ok(())
}

#[laravel::test]
async fn advanced_and_the_service_share_one_replica_count(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let url = format!("/services/{}", f.service.id);

    let saved = app
        .put(format!("{url}/swarm"))
        .acting_as(&f.owner)
        .json(json!({ "settings": { "mode": { "Replicated": { "Replicas": 3 } } } }))
        .await;
    saved.assert_ok();
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.replicas, 3);
    assert_eq!(
        service.swarm().unwrap().take_replicas(),
        None,
        "no second count is stored"
    );

    app.patch(&url)
        .acting_as(&f.owner)
        .json(json!({ "replicas": 5 }))
        .await
        .assert_redirect();
    let shown = app.get(format!("{url}/swarm")).acting_as(&f.owner).await;
    assert_eq!(shown.json()["settings"]["mode"]["Replicated"]["Replicas"], 5);

    // Saving something else keeps the count.
    app.patch(format!("{url}/swarm/labels"))
        .acting_as(&f.owner)
        .json(json!({ "team": "a" }))
        .await
        .assert_ok();
    assert_eq!(Service::find_or_fail(f.service.id).await?.replicas, 5);
    Ok(())
}

#[laravel::test]
async fn settings_show_what_a_deploy_applies_when_nothing_is_saved(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        restart_policy: Some("on-failure"),
        container_labels: Some("team=core"),
    })
    .await?;
    let url = format!("/services/{}/swarm", f.service.id);

    let view = app.get(&url).acting_as(&f.owner).await.json();
    assert!(view["settings"]["update_config"].is_null(), "{view}");
    assert_eq!(view["defaults"]["update_config"]["Order"], "start-first");
    assert_eq!(view["defaults"]["restart_policy"]["Condition"], "on-failure");
    assert_eq!(view["defaults"]["labels"]["team"], "core");

    create!(ServiceMount {
        service_id: f.service.id,
        mount_type: "volume",
        source: "data",
        target: "/data",
        read_only: false,
    })
    .await?;
    let view = app.get(&url).acting_as(&f.owner).await.json();
    assert_eq!(view["defaults"]["update_config"]["Order"], "stop-first");
    Ok(())
}

#[laravel::test]
async fn a_node_pin_stays_behind_when_the_service_leaves_its_cluster(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let mut servers = Vec::new();
    for cluster in ["one", "one", "two"] {
        let mut server = server_in_swarm(&f.owner, Some("manager")).await?;
        update!(server {
            swarm_cluster_id: Some(cluster)
        })
        .await?;
        servers.push(server.id);
    }
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        server_id: Some(servers[0]),
        swarm_settings: Some(json!({ "pinned_node": "node-a" }).to_string()),
    })
    .await?;

    for (server, pinned) in [(servers[1], Some("node-a")), (servers[2], None)] {
        app.patch(format!("/services/{}", service.id))
            .acting_as(&f.owner)
            .json(json!({ "server_id": server }))
            .await
            .assert_redirect();
        let settings = Service::find_or_fail(service.id).await?.swarm().unwrap();
        assert_eq!(settings.pinned_node.as_deref(), pinned);
    }
    Ok(())
}

#[path = "../database/migrations/2026_12_23_000100_move_swarm_replicas_to_services.rs"]
mod move_swarm_replicas;

#[laravel::test]
async fn an_older_count_inside_the_mode_moves_to_the_service(_app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        swarm_settings: Some(r#"{"mode":{"Replicated":{"Replicas":4}},"labels":{"team":"a"}}"#),
    })
    .await?;

    laravel::db::transaction(async |tx| move_swarm_replicas::migrate(tx).await).await?;

    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.replicas, 4);
    let mut settings = service.swarm().unwrap();
    assert_eq!(settings.take_replicas(), None);
    assert_eq!(settings.labels.unwrap()["team"], "a");
    Ok(())
}

#[laravel::test]
async fn swarm_can_only_be_chosen_on_a_server_that_is_in_one(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Standalone).await?;
    let plain = server_in_swarm(&f.owner, None).await?;
    let url = format!("/services/{}", f.service.id);

    let request = app
        .patch(&url)
        .acting_as(&f.owner)
        .json(json!({ "server_id": plain.id, "deploy_mode": "swarm" }));
    let refused = answered(async { request.await }).await?;
    refused.assert_conflict();
    assert_eq!(
        Service::find_or_fail(f.service.id).await?.deploy_mode,
        DeployMode::Standalone
    );

    let mut manager = server_in_swarm(&f.owner, Some("manager")).await?;
    update!(manager { name: "manager" }).await?;
    let request = app
        .patch(&url)
        .acting_as(&f.owner)
        .json(json!({ "server_id": manager.id, "deploy_mode": "swarm" }));
    answered(async { request.await }).await?.assert_redirect();
    assert_eq!(
        Service::find_or_fail(f.service.id).await?.deploy_mode,
        DeployMode::Swarm
    );

    // Compose services pick Swarm through the STACK type instead.
    let compose = fixture_compose(&f.owner).await?;
    let request = app
        .patch(format!("/services/{}", compose.id))
        .acting_as(&f.owner)
        .json(json!({ "server_id": manager.id, "deploy_mode": "swarm" }));
    answered(async { request.await }).await?.assert_unprocessable();
    Ok(())
}

#[laravel::test]
async fn swarm_is_refused_when_no_manager_answers(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Standalone).await?;
    let (mut manager, worker) = cluster(&f.owner).await?;
    update!(manager {
        agent_status: AgentStatus::Disconnected,
    })
    .await?;

    app.patch(format!("/services/{}", f.service.id))
        .acting_as(&f.owner)
        .json(json!({ "server_id": worker.id, "deploy_mode": "swarm" }))
        .await
        .assert_conflict();
    Ok(())
}

async fn fixture_compose(owner: &User) -> laravel::Result<Service> {
    let project = Project::query()
        .filter(Project::user_id.eq(owner.id))
        .first()
        .await?
        .expect("the fixture project");
    create!(Service {
        project_id: project.id,
        name: "stack",
        kind: ServiceKind::Compose,
        port: 80,
    })
    .await
}

async fn created_mode(app: &Application, f: &Fixture, server: &Server, kind: &str) -> laravel::Result<DeployMode> {
    let name = format!("new-{kind}-{}", server.id);
    app.post(format!("/projects/{}/services", f.service.project_id))
        .acting_as(&f.owner)
        .json(json!({ "server_id": server.id, "name": name, "kind": kind }))
        .await;
    let service = Service::query()
        .filter(Service::name.eq(name))
        .first()
        .await?
        .expect("service should exist");
    Ok(service.deploy_mode)
}

#[laravel::test]
async fn new_services_default_to_swarm_only_on_a_swarm_manager(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Standalone).await?;
    let manager = server_in_swarm(&f.owner, Some("manager")).await?;
    let mut plain = server_in_swarm(&f.owner, None).await?;
    // A fresh check means the panel does not probe the unreachable test host.
    update!(plain {
        swarm_checked_at: Some(laravel::now())
    })
    .await?;

    for kind in ["app", "database"] {
        assert_eq!(created_mode(&app, &f, &manager, kind).await?, DeployMode::Swarm);
        assert_eq!(created_mode(&app, &f, &plain, kind).await?, DeployMode::Standalone);
    }
    assert_eq!(
        created_mode(&app, &f, &manager, "compose").await?,
        DeployMode::Standalone
    );
    Ok(())
}

/// A manager (`node-m1`) and a worker (`node-w1`) of one cluster.
async fn cluster(owner: &User) -> laravel::Result<(Server, Server)> {
    let mut manager = server_in_swarm(owner, Some("manager")).await?;
    update!(manager {
        name: "manager-1",
        swarm_cluster_id: Some("c1"),
        swarm_node_id: Some("node-m1"),
    })
    .await?;
    let mut worker = server_in_swarm(owner, Some("worker")).await?;
    update!(worker {
        name: "worker-1",
        swarm_cluster_id: Some("c1"),
        swarm_node_id: Some("node-w1"),
        swarm_manager_server_id: Some(manager.id),
        swarm_checked_at: Some(laravel::now()),
    })
    .await?;
    Ok((manager, worker))
}

async fn record_hostnames(manager: &Server) -> laravel::Result<()> {
    let node = |id: &str, hostname: &str| {
        serde_json::from_value::<SwarmNode>(json!({
            "id": id, "hostname": hostname, "role": "worker", "availability": "active", "status": "ready",
            "addr": "", "leader": false, "reachability": null, "engine_version": "27", "labels": {}, "current": false,
        }))
    };
    let overview = SwarmOverview {
        nodes: vec![node("node-m1", "host-m1")?, node("node-w1", "host-w1")?],
        ..SwarmOverview::default()
    };
    let state = serde_json::to_string(&overview)?;
    create!(SwarmSnapshot {
        server_id: manager.id,
        state: Some(state.as_str()),
        synced_at: Some(laravel::now()),
    })
    .await?;
    Ok(())
}

async fn submit(
    app: &Application,
    f: &Fixture,
    name: &str,
    body: serde_json::Value,
) -> laravel::Result<Option<Service>> {
    let mut input = json!({ "name": name, "kind": "app" });
    for (key, value) in body.as_object().expect("an object") {
        input[key] = value.clone();
    }
    let request = app
        .post(format!("/projects/{}/services", f.service.project_id))
        .acting_as(&f.owner)
        .json(input);
    answered(async { request.await }).await?;
    Service::query().filter(Service::name.eq(name)).first().await
}

#[laravel::test]
async fn a_new_service_on_a_worker_runs_on_swarm_pinned_to_it(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Standalone).await?;
    let (manager, worker) = cluster(&f.owner).await?;

    let created = submit(&app, &f, "on-worker", json!({ "server_id": worker.id }))
        .await?
        .expect("created");
    assert_eq!(created.deploy_mode, DeployMode::Swarm);
    assert_eq!(created.swarm_target, Some(SwarmTarget::Pinned));
    assert!(created.runs_on_cluster());
    assert!(matches!(
        created.swarm_target_on(&worker).placement(&worker),
        Ok(PlacementTarget::Node { node_id, .. }) if node_id == "node-w1"
    ));

    let managed = submit(&app, &f, "on-manager", json!({ "server_id": manager.id }));
    let managed = answered(managed).await??.expect("created");
    assert_eq!(managed.deploy_mode, DeployMode::Swarm);
    assert_eq!(managed.swarm_target, Some(SwarmTarget::Pinned));

    let chosen = submit(
        &app,
        &f,
        "anywhere",
        json!({ "server_id": worker.id, "swarm_target": "anywhere" }),
    )
    .await?
    .expect("created");
    assert_eq!(chosen.swarm_target, Some(SwarmTarget::Anywhere));

    let standalone = submit(
        &app,
        &f,
        "standalone",
        json!({ "server_id": worker.id, "deploy_mode": "standalone" }),
    )
    .await?
    .expect("created");
    assert_eq!(standalone.deploy_mode, DeployMode::Standalone);
    Ok(())
}

#[laravel::test]
async fn impossible_modes_and_targets_create_nothing(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Standalone).await?;
    let (_, worker) = cluster(&f.owner).await?;
    let mut plain = server_in_swarm(&f.owner, None).await?;
    update!(plain {
        swarm_checked_at: Some(laravel::now())
    })
    .await?;

    for (name, body) in [
        ("plain", json!({ "server_id": plain.id, "deploy_mode": "swarm" })),
        (
            "plain-target",
            json!({ "server_id": plain.id, "swarm_target": "pinned" }),
        ),
        (
            "contradiction",
            json!({ "server_id": worker.id, "deploy_mode": "standalone", "swarm_target": "pinned" }),
        ),
        ("no-server", json!({ "deploy_mode": "swarm" })),
        (
            "stack",
            json!({ "server_id": worker.id, "kind": "compose", "swarm_target": "pinned" }),
        ),
        (
            "libsql",
            json!({ "server_id": worker.id, "kind": "database", "db_kind": "libsql", "deploy_mode": "swarm" }),
        ),
        (
            "replica",
            json!({
                "server_id": worker.id, "kind": "database", "db_kind": "libsql", "swarm_target": "pinned",
                "sqld_node": "replica", "sqld_primary_url": "http://primary:5001",
            }),
        ),
    ] {
        assert!(submit(&app, &f, name, body).await?.is_none(), "{name}");
    }

    let libsql = submit(
        &app,
        &f,
        "libsql-default",
        json!({ "server_id": worker.id, "kind": "database", "db_kind": "libsql" }),
    )
    .await?
    .expect("created");
    assert_eq!(libsql.deploy_mode, DeployMode::Standalone);
    app.patch(format!("/services/{}", libsql.id))
        .acting_as(&f.owner)
        .json(json!({ "deploy_mode": "swarm" }))
        .await
        .assert_unprocessable();
    Ok(())
}

#[laravel::test]
async fn the_target_is_saved_and_cleared_on_update(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::App, DeployMode::Swarm).await?;
    let (_, worker) = cluster(&f.owner).await?;
    let url = format!("/services/{}", f.service.id);

    for (sent, stored) in [
        (json!("anywhere"), Some(SwarmTarget::Anywhere)),
        (json!("pinned"), Some(SwarmTarget::Pinned)),
        (json!(null), None),
    ] {
        let request = app
            .patch(&url)
            .acting_as(&f.owner)
            .json(json!({ "server_id": worker.id, "swarm_target": sent }));
        answered(async { request.await }).await?.assert_redirect();
        assert_eq!(Service::find_or_fail(f.service.id).await?.swarm_target, stored);
    }
    let request = app
        .patch(&url)
        .acting_as(&f.owner)
        .json(json!({ "deploy_mode": "standalone", "swarm_target": "pinned" }));
    answered(async { request.await }).await?.assert_unprocessable();
    Ok(())
}

#[laravel::test]
async fn a_database_is_not_retargeted_away_from_its_data(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Database, DeployMode::Swarm).await?;
    let (manager, worker) = cluster(&f.owner).await?;
    record_hostnames(&manager).await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        server_id: Some(manager.id),
        swarm_settings: Some(json!({ "pinned_node": "host-m1" }).to_string()),
    })
    .await?;
    let url = format!("/services/{}", service.id);

    for body in [
        json!({ "server_id": worker.id }),
        json!({ "server_id": worker.id, "swarm_target": "pinned" }),
        json!({ "server_id": worker.id, "deploy_mode": "standalone" }),
    ] {
        let request = app.patch(&url).acting_as(&f.owner).json(body);
        let refused = answered(async { request.await }).await?;
        refused.assert_conflict();
    }
    let unchanged = Service::find_or_fail(service.id).await?;
    assert_eq!(unchanged.server_id, Some(manager.id));
    assert_eq!(
        unchanged.stranded_data(DeployMode::Swarm, None, &worker).await?,
        Some("Data is on host-m1. Move it first, or set the target back.".to_string())
    );

    // Unpinned placement keeps the saved data pin, and pinning to the data's own node is fine.
    for body in [
        json!({ "server_id": worker.id, "swarm_target": "anywhere" }),
        json!({ "server_id": manager.id, "swarm_target": "pinned" }),
    ] {
        let request = app.patch(&url).acting_as(&f.owner).json(body);
        answered(async { request.await }).await?.assert_redirect();
    }
    Ok(())
}

#[laravel::test]
async fn a_deployed_standalone_database_only_joins_swarm_on_its_own_node(app: Application) -> laravel::Result<()> {
    let f = fixture(ServiceKind::Database, DeployMode::Standalone).await?;
    let (manager, worker) = cluster(&f.owner).await?;
    let mut service = Service::find_or_fail(f.service.id).await?;
    update!(service {
        server_id: Some(worker.id),
        last_deployed_at: Some(laravel::now()),
    })
    .await?;
    let url = format!("/services/{}", service.id);

    for body in [
        json!({ "deploy_mode": "swarm", "swarm_target": "anywhere" }),
        json!({ "deploy_mode": "swarm", "server_id": manager.id }),
    ] {
        let request = app.patch(&url).acting_as(&f.owner).json(body);
        answered(async { request.await }).await?.assert_conflict();
    }
    let request = app
        .patch(&url)
        .acting_as(&f.owner)
        .json(json!({ "deploy_mode": "swarm" }));
    answered(async { request.await }).await?.assert_redirect();
    Ok(())
}

/// A running Swarm service with a saved replica count, and the name of its one stack service.
async fn deployed_on_swarm(kind: ServiceKind, replicas: i32) -> laravel::Result<(Fixture, String)> {
    let mut f = fixture(kind, DeployMode::Swarm).await?;
    let server = server_in_swarm(&f.owner, Some("manager")).await?;
    update!(f.service {
        server_id: Some(server.id),
        replicas: replicas,
        status: ServiceStatus::Running,
    })
    .await?;
    let name = format!("openoxide-svc-{}_app", f.service.id);
    Ok((f, name))
}

async fn sent_with(word: &str) -> laravel::Result<Vec<String>> {
    let needle = format!("\"{word}\"");
    Ok(AgentCommand::query()
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| command.payload.into_inner())
        .filter(|payload| payload.contains(&needle))
        .collect())
}

/// Runs a one-step workflow that starts or stops the service, and returns how the run ended.
async fn control_by_workflow(app: &Application, f: &Fixture, action: &str) -> laravel::Result<WorkflowRunStatus> {
    let graph = json!({
        "nodes": [
            { "id": "trigger", "config": { "kind": "trigger" } },
            { "id": "control", "config": { "kind": "service_control", "service_id": f.service.id, "action": action } },
        ],
        "edges": [{ "source": "trigger", "target": "control", "branch": "next" }],
    });
    let workflow = create!(Workflow {
        user_id: f.owner.id,
        name: action,
        trigger: serde_json::from_value::<WorkflowTrigger>(json!({ "kind": "manual" })).unwrap(),
        graph: serde_json::from_value::<WorkflowGraph>(graph).unwrap(),
        enabled: true,
    })
    .await?;
    let run = app::actions::workflows::queue_run(&workflow, WorkflowTriggerKind::Manual, json!({})).await?;
    app.job(RunWorkflow { run_id: run.id }).await.assert_succeeded();
    Ok(WorkflowRun::find_or_fail(run.id).await?.status)
}

#[laravel::test]
async fn stopping_scales_to_zero_and_keeps_the_saved_count(app: Application) -> laravel::Result<()> {
    let (f, name) = deployed_on_swarm(ServiceKind::App, 3).await?;

    let stopped = answered_with(Some(&name), async {
        app.post(format!("/services/{}/stop", f.service.id))
            .acting_as(&f.owner)
            .await
    })
    .await?;
    stopped.assert_redirect();

    assert!(sent_with(&format!("{name}=0")).await?.len() == 1);
    assert!(sent_with("rm").await?.is_empty(), "the stack stays");
    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.status, ServiceStatus::Stopped);
    assert_eq!(service.replicas, 3);
    Ok(())
}

#[laravel::test]
async fn starting_restores_the_saved_count(app: Application) -> laravel::Result<()> {
    let (mut f, name) = deployed_on_swarm(ServiceKind::App, 3).await?;
    update!(f.service {
        status: ServiceStatus::Stopped,
    })
    .await?;
    let _queue = queue::fake();
    let _broadcasts = broadcast::fake();

    let ended = answered_with(Some(&name), control_by_workflow(&app, &f, "start")).await??;

    assert_eq!(ended, WorkflowRunStatus::Succeeded);
    assert_eq!(sent_with(&format!("{name}=3")).await?.len(), 1);
    assert_eq!(
        Service::find_or_fail(f.service.id).await?.status,
        ServiceStatus::Running
    );
    assert!(Deployment::query().get().await?.is_empty(), "no redeploy");
    Ok(())
}

#[laravel::test]
async fn starting_with_no_saved_count_runs_one_database(app: Application) -> laravel::Result<()> {
    let (f, name) = deployed_on_swarm(ServiceKind::Database, 0).await?;
    let _queue = queue::fake();
    let _broadcasts = broadcast::fake();

    let ended = answered_with(Some(&name), control_by_workflow(&app, &f, "start")).await??;

    assert_eq!(ended, WorkflowRunStatus::Succeeded);
    assert_eq!(sent_with(&format!("{name}=1")).await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn a_service_never_deployed_on_swarm_is_told_to_deploy(app: Application) -> laravel::Result<()> {
    let (f, _) = deployed_on_swarm(ServiceKind::App, 2).await?;

    let refused = answered(async {
        app.post(format!("/services/{}/stop", f.service.id))
            .acting_as(&f.owner)
            .json(json!({}))
            .await
    })
    .await?;

    refused.assert_conflict();
    assert!(refused.json().to_string().contains("Deploy it first"));
    assert!(sent_with("scale").await?.is_empty());
    assert_eq!(
        Service::find_or_fail(f.service.id).await?.status,
        ServiceStatus::Running
    );
    Ok(())
}

#[laravel::test]
async fn deleting_removes_the_stack(app: Application) -> laravel::Result<()> {
    let (f, name) = deployed_on_swarm(ServiceKind::App, 2).await?;
    let _queue = queue::fake();

    let deleted = answered_with(Some(&name), async {
        app.delete(format!("/services/{}", f.service.id))
            .acting_as(&f.owner)
            .await
    })
    .await?;
    deleted.assert_redirect();

    let removals = sent_with("rm").await?;
    assert!(
        removals.iter().any(|payload| payload.contains("\"stack\"")),
        "{removals:?}"
    );
    assert!(Service::find(f.service.id).await?.is_none());
    Ok(())
}
