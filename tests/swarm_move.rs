//! Moving a database's data between two cluster nodes, with both hosts answered by fake agents.

use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, DeployMode, Project, Server, ServerStatus, ServerTransport, Service,
    ServiceKind, User,
};
use app::services::deploy::data_dir;
use app::services::log_files::{self, LogKind};
use app::services::swarm::move_data::{MoveError, MoveOutcome, MovePlan, MoveStep, move_service_data};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

struct Fixture {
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

/// A Swarm Postgres whose data is pinned to the manager.
async fn fixture() -> laravel::Result<Fixture> {
    let owner = create!(User {
        name: "Operator",
        email: "move@example.com",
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
        slug: "move",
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
    let pin = json!({
        "pinned_node": "host-m1",
        "pinned_node_id": "node-m1",
        "pinned_server_id": manager.id,
    });
    update!(service {
        deploy_mode: DeployMode::Swarm,
        db_kind: Some("postgres"),
        swarm_settings: Some(pin.to_string()),
    })
    .await?;

    Ok(Fixture {
        manager,
        worker,
        service,
    })
}

#[derive(Clone, Copy, Default)]
struct Hosts {
    destination_holds_data: bool,
    extract_fails: bool,
}

/// What both hosts were asked, in order.
struct Asked(Vec<(u64, String)>);

impl Asked {
    fn position(&self, needle: &str) -> Option<usize> {
        self.0.iter().position(|(_, payload)| payload.contains(needle))
    }

    fn any(&self, needle: &str) -> bool {
        self.position(needle).is_some()
    }
}

fn reply(f: &Fixture, hosts: Hosts, server: u64, payload: &str, extracted: bool, aside: bool) -> (i32, String) {
    let has = |words: &[&str]| words.iter().all(|word| payload.contains(&format!("\"{word}\"")));
    let out = |text: String| (0, text);
    if has(&["info"]) {
        return out(json!({ "LocalNodeState": "active", "ControlAvailable": true, "NodeID": "node-m1" }).to_string());
    }
    if has(&["node", "ls"]) {
        return out(format!(
            "{}\n{}",
            json!({ "ID": "node-m1" }),
            json!({ "ID": "node-w1" })
        ));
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
        return out(json!([
            node("node-m1", "manager", "host-m1"),
            node("node-w1", "worker", "host-w1")
        ])
        .to_string());
    }
    if has(&["service", "inspect"]) {
        return out(json!([{ "Spec": { "Mode": { "Replicated": { "Replicas": 1 } } } }]).to_string());
    }
    if payload.contains("find") {
        let holds = server == f.manager.id || extracted || (hosts.destination_holds_data && !aside);
        let dir = data_dir(f.service.id);
        return out(if holds {
            format!("{dir}/PG_VERSION\t3\t0.0\n")
        } else {
            String::new()
        });
    }
    if hosts.extract_fails && payload.contains("-xf") {
        return (2, "tar: write error".into());
    }
    if payload.contains("cat") && payload.contains(".tar") && !payload.contains("-cf") {
        return out("archive".into());
    }
    out(String::new())
}

async fn moved(f: &Fixture, hosts: Hosts, plan: MovePlan) -> laravel::Result<(Result<MoveOutcome, MoveError>, Asked)> {
    let answers = async {
        let (mut extracted, mut aside) = (false, false);
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let (code, output) = reply(f, hosts, command.server_id, &command.payload, extracted, aside);
                extracted |= code == 0 && command.payload.contains("-xf");
                aside |= command.payload.contains(".before-move-") && command.payload.contains("mv");
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, &output).await?;
                let status = if code == 0 {
                    AgentCommandStatus::Succeeded
                } else {
                    AgentCommandStatus::Failed
                };
                update!(command {
                    status: status,
                    exit_code: Some(code),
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
    let result = tokio::select! {
        result = move_service_data(plan) => result,
        stopped = answers => {
            stopped?;
            unreachable!()
        }
    };
    let commands = AgentCommand::query()
        .order_by(AgentCommand::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|command| (command.server_id, command.payload.into_inner()))
        .collect();

    Ok((result, Asked(commands)))
}

fn plan(f: &Fixture) -> MovePlan {
    MovePlan::new(f.service.id, f.manager.clone(), f.worker.clone())
}

#[laravel::test]
async fn data_is_stopped_copied_verified_and_repinned(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;

    let (result, asked) = moved(&f, Hosts::default(), plan(&f)).await?;

    let outcome = result.unwrap_or_else(|error| panic!("{error} {:?}", asked.0));
    let dir = data_dir(f.service.id);
    assert_eq!(outcome.items[0].source_path, dir);
    assert_eq!(outcome.items[0].bytes, 3);
    assert_eq!(outcome.items[0].replaced_path, None);

    let stopped = asked.position("_app=0\"").expect("scaled to zero");
    assert!(stopped < asked.position("-cf").expect("archived"));
    assert!(!asked.any("_app=1\""), "a deploy starts it on the new node");
    assert!(!asked.any("volume\",\"rm"));

    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.server_id, Some(f.worker.id));
    let settings = service.swarm().expect("settings");
    assert_eq!(settings.pinned_node.as_deref(), Some("host-w1"));
    assert_eq!(settings.pinned_node_id.as_deref(), Some("node-w1"));
    assert_eq!(settings.pinned_server_id, Some(f.worker.id));

    Ok(())
}

#[laravel::test]
async fn a_destination_with_data_is_refused_before_the_service_stops(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let hosts = Hosts {
        destination_holds_data: true,
        ..Hosts::default()
    };

    let (result, asked) = moved(&f, hosts, plan(&f)).await?;

    let error = result.expect_err("refused");
    assert_eq!(error.step, MoveStep::Preflight);
    assert!(error.message.contains("already holds data"), "{error}");
    assert!(!asked.any("_app=0\""));
    assert!(!asked.any("-cf") && !asked.any("-xf"));
    assert_eq!(Service::find_or_fail(f.service.id).await?.server_id, Some(f.manager.id));

    Ok(())
}

#[laravel::test]
async fn an_allowed_overwrite_sets_the_old_destination_data_aside(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let hosts = Hosts {
        destination_holds_data: true,
        ..Hosts::default()
    };

    let (result, asked) = moved(&f, hosts, plan(&f).overwrite_destination()).await?;

    let outcome = result.unwrap_or_else(|error| panic!("{error} {:?}", asked.0));
    let replaced = outcome.items[0].replaced_path.clone().expect("kept aside");
    assert!(replaced.starts_with(&format!("{}.before-move-", data_dir(f.service.id))));

    Ok(())
}

#[laravel::test]
async fn a_failed_copy_keeps_the_old_pin_and_restarts_the_service(_app: Application) -> laravel::Result<()> {
    let f = fixture().await?;
    let hosts = Hosts {
        extract_fails: true,
        ..Hosts::default()
    };

    let (result, asked) = moved(&f, hosts, plan(&f)).await?;

    let error = result.expect_err("copy failed");
    assert_eq!(error.step, MoveStep::Copy, "{error}");
    assert!(error.recovery.contains("still pinned to manager-1"), "{error}");
    assert!(asked.position("_app=1\"") > asked.position("_app=0\""));
    // Only the temporary archives are removed.
    assert!(asked.any("'rm'"));
    assert!(
        asked
            .0
            .iter()
            .filter(|(_, payload)| payload.contains("'rm'"))
            .all(|(_, payload)| payload.contains("/opt/openoxide/moves/"))
    );

    let service = Service::find_or_fail(f.service.id).await?;
    assert_eq!(service.server_id, Some(f.manager.id));
    assert_eq!(service.swarm_settings, f.service.swarm_settings);

    Ok(())
}
