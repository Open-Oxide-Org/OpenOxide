use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerStatus, SwarmSnapshot, User, Workspace,
};
use app::services::log_files::{self, LogKind};
use app::services::swarm::{
    NodeState, PlacementTarget, SwarmNode, SwarmOverview, agent_refused, control, follow_new_leader, link_members,
    manager_unreachable, quorum_message, resolve,
};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::docker::core::types::{NodeAvailability, NodeRole};
use os::exec::ExecError;

const MANAGER: &str = r#"{"LocalNodeState":"active","ControlAvailable":true,"NodeID":"m"}"#;
const LEADERLESS: &str = r#"{"LocalNodeState":"active","ControlAvailable":true,"NodeID":"m","Error":"rpc error: code = Unknown desc = The swarm does not have a leader."}"#;

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Swarm",
        email: email,
        password: "password123",
    })
    .await
}

/// A cluster member. `connected` decides whether its host answers at all.
async fn member(owner: &User, name: &str, role: &str, connected: bool) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: "10.0.0.2",
    })
    .await?;
    let status = if connected {
        ServerStatus::Online
    } else {
        ServerStatus::Offline
    };
    let agent = if connected {
        AgentStatus::Connected
    } else {
        AgentStatus::Disconnected
    };
    update!(server {
        transport: app::models::ServerTransport::Agent,
        status: status,
        agent_status: agent,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
        swarm_state: Some("active"),
        swarm_role: Some(role),
        swarm_node_id: Some(name),
        swarm_cluster_id: Some("cluster-a"),
    })
    .await?;
    if role == "manager" {
        let id = server.id;
        update!(server {
            swarm_manager_server_id: Some(id),
        })
        .await?;
    }
    Server::find_or_fail(server.id).await
}

async fn follow(server: &mut Server, manager_id: u64) -> laravel::Result<()> {
    update!(server {
        swarm_manager_server_id: Some(manager_id),
    })
    .await
}

async fn pointer(server: &Server) -> laravel::Result<Option<u64>> {
    Ok(Server::find_or_fail(server.id).await?.swarm_manager_server_id)
}

/// Answers every `docker info` the panel sends with `response`.
async fn host<T>(work: impl Future<Output = T>, response: &'static str) -> laravel::Result<T> {
    let answer = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, response).await?;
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

fn node(id: &str, role: NodeRole, addr: &str, leader: bool) -> SwarmNode {
    SwarmNode {
        id: id.into(),
        hostname: id.into(),
        role,
        availability: NodeAvailability::Active,
        status: NodeState::Ready,
        addr: addr.into(),
        leader,
        reachability: None,
        engine_version: String::new(),
        labels: Default::default(),
        current: false,
        server_status: None,
    }
}

#[laravel::test]
async fn a_worker_with_no_pointer_finds_a_manager_of_its_cluster_and_keeps_it(
    _app: Application,
) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let manager = member(&owner, "m1", "manager", true).await?;
    let worker = member(&owner, "w1", "worker", true).await?;

    assert_eq!(worker.control_server().await.unwrap().id, manager.id);
    let (found, _) = host(control(&worker), MANAGER).await?.unwrap();

    assert_eq!(found.id, manager.id);
    assert_eq!(pointer(&worker).await?, Some(manager.id));
    Ok(())
}

#[laravel::test]
async fn a_dead_or_deleted_manager_is_replaced_for_every_follower(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let dead = member(&owner, "m1", "manager", false).await?;
    let live = member(&owner, "m2", "manager", true).await?;
    let mut worker = member(&owner, "w1", "worker", true).await?;
    follow(&mut worker, dead.id).await?;
    let mut sibling = member(&owner, "w2", "worker", true).await?;
    follow(&mut sibling, dead.id).await?;

    let (found, _) = host(control(&worker), MANAGER).await?.unwrap();

    assert_eq!(found.id, live.id);
    assert_eq!(pointer(&worker).await?, Some(live.id));
    assert_eq!(pointer(&sibling).await?, Some(live.id));
    assert_eq!(pointer(&dead).await?, Some(dead.id));

    follow(&mut worker, 999_999).await?;
    let (found, _) = host(control(&worker), MANAGER).await?.unwrap();
    assert_eq!(found.id, live.id);
    assert_eq!(pointer(&worker).await?, Some(live.id));
    Ok(())
}

#[laravel::test]
async fn the_last_known_leader_is_preferred_without_counting_as_a_failover(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let recorded = member(&owner, "m1", "manager", true).await?;
    let leader = member(&owner, "m2", "manager", true).await?;
    let mut worker = member(&owner, "w1", "worker", true).await?;
    follow(&mut worker, recorded.id).await?;
    let overview = SwarmOverview {
        nodes: vec![
            node("m1", NodeRole::Manager, "", false),
            node("m2", NodeRole::Manager, "", true),
        ],
        ..SwarmOverview::default()
    };
    let state = serde_json::to_string(&overview).unwrap();
    create!(SwarmSnapshot {
        server_id: recorded.id,
        state: Some(state.as_str()),
        synced_at: Some(laravel::now()),
    })
    .await?;

    let (found, _) = host(control(&worker), MANAGER).await?.unwrap();

    assert_eq!(found.id, leader.id);
    assert_eq!(pointer(&worker).await?, Some(recorded.id));
    // A manager still answers for itself.
    assert_eq!(recorded.control_server().await.unwrap().id, recorded.id);
    let (own, _) = host(control(&recorded), MANAGER).await?.unwrap();
    assert_eq!(own.id, recorded.id);
    Ok(())
}

#[laravel::test]
async fn access_follows_the_workspace_not_the_owner(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let colleague = user("b@example.com").await?;
    let shared = Workspace::open(&owner, "Shared", false).await?;
    let other = Workspace::open(&owner, "Other", false).await?;
    let mut manager = member(&colleague, "m1", "manager", true).await?;
    update!(manager {
        workspace_id: Some(shared.id),
    })
    .await?;
    let mut worker = member(&owner, "w1", "worker", true).await?;
    update!(worker {
        workspace_id: Some(shared.id),
    })
    .await?;

    assert_eq!(worker.control_server().await.unwrap().id, manager.id);

    follow(&mut worker, manager.id).await?;
    update!(worker {
        workspace_id: Some(other.id),
    })
    .await?;
    assert!(worker.control_server().await.is_err());
    Ok(())
}

#[laravel::test]
async fn lost_quorum_says_how_many_managers_are_reachable(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    member(&owner, "m1", "manager", false).await?;
    member(&owner, "m2", "manager", false).await?;
    let worker = member(&owner, "w1", "worker", true).await?;

    let error = control(&worker).await.map(|_| ()).unwrap_err();
    assert_eq!(error, quorum_message(0, 2));
    assert_eq!(
        error,
        "Cluster has no quorum: 0 of 2 managers reachable. Running apps continue; deploys are blocked."
    );

    member(&owner, "m3", "manager", true).await?;
    let error = host(control(&worker), LEADERLESS).await?.map(|_| ()).unwrap_err();
    assert_eq!(error, quorum_message(1, 3));
    Ok(())
}

#[laravel::test]
async fn a_worker_is_pinned_to_its_node_and_a_manager_is_not(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let manager = member(&owner, "m1", "manager", true).await?;
    let worker = member(&owner, "w1", "worker", true).await?;

    let route = host(resolve(&worker), MANAGER).await?.unwrap();
    assert_eq!(route.control.id, manager.id);
    assert!(matches!(
        route.target,
        PlacementTarget::Node { server, node_id } if server.id == worker.id && node_id == "w1"
    ));
    let route = host(resolve(&manager), MANAGER).await?.unwrap();
    assert!(matches!(route.target, PlacementTarget::Anywhere));

    let mut unsynced = worker.clone();
    update!(unsynced {
        swarm_node_id: None::<&str>,
    })
    .await?;
    let error = host(resolve(&unsynced), MANAGER).await?.map(|_| ()).unwrap_err();
    assert!(error.contains("node id"), "{error}");
    Ok(())
}

#[laravel::test]
async fn members_are_linked_by_node_id_and_their_pointers_healed(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let colleague = user("b@example.com").await?;
    let shared = Workspace::open(&owner, "Shared", false).await?;
    let mut manager = member(&owner, "m1", "manager", true).await?;
    update!(manager {
        workspace_id: Some(shared.id),
    })
    .await?;
    let second = member(&owner, "m2", "manager", true).await?;
    // Joined over an address the panel does not know it by, with no manager recorded.
    let unlinked = member(&colleague, "w1", "worker", true).await?;
    let mut stale = member(&owner, "w2", "worker", true).await?;
    follow(&mut stale, 999_999).await?;
    let mut settled = member(&owner, "w3", "worker", true).await?;
    follow(&mut settled, second.id).await?;
    let mut outsider = member(&colleague, "w4", "worker", true).await?;
    for server in [&unlinked, &stale, &settled, &second] {
        let mut server = server.clone();
        update!(server {
            workspace_id: Some(shared.id),
        })
        .await?;
    }
    update!(outsider {
        host: "10.0.9.9".to_string(),
        swarm_role: None::<&str>,
        swarm_node_id: None::<&str>,
        swarm_cluster_id: None::<&str>,
    })
    .await?;
    let manager = Server::find_or_fail(manager.id).await?;

    link_members(
        &manager,
        &[
            node("m2", NodeRole::Manager, "192.168.0.2", false),
            node("w1", NodeRole::Worker, "192.168.0.3", false),
            node("w2", NodeRole::Worker, "192.168.0.4", false),
            node("w3", NodeRole::Worker, "192.168.0.5", false),
            node("w4", NodeRole::Worker, "10.0.9.9", false),
        ],
    )
    .await
    .unwrap();

    assert_eq!(pointer(&unlinked).await?, Some(manager.id));
    assert_eq!(pointer(&stale).await?, Some(manager.id));
    assert_eq!(pointer(&settled).await?, Some(second.id));
    assert_eq!(pointer(&second).await?, Some(second.id));
    assert_eq!(Server::find_or_fail(outsider.id).await?.swarm_node_id, None);
    Ok(())
}

#[laravel::test]
async fn an_address_match_never_takes_a_node_another_server_recorded(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let manager = member(&owner, "m1", "manager", true).await?;
    member(&owner, "w1", "worker", true).await?;
    let twin = create!(Server {
        user_id: owner.id,
        name: "twin",
        host: "10.0.0.2",
    })
    .await?;

    link_members(&manager, &[node("w1", NodeRole::Worker, "10.0.0.2", false)])
        .await
        .unwrap();
    assert_eq!(Server::find_or_fail(twin.id).await?.swarm_node_id, None);

    link_members(&manager, &[node("new", NodeRole::Worker, "10.0.0.2", false)])
        .await
        .unwrap();
    let linked = Server::find_or_fail(twin.id).await?;
    assert_eq!(linked.swarm_node_id.as_deref(), Some("new"));
    assert_eq!(linked.swarm_manager_server_id, Some(manager.id));
    Ok(())
}

#[test]
fn an_old_agents_refusal_is_told_apart_from_a_lost_manager() {
    let refusals = [
        "docker node `ps` is not allow-listed",
        "docker stack `config` is not allow-listed",
        "docker service update flag `--health-cmd` is not allowed",
    ];
    for message in refusals {
        let grpc = ExecError::Agent(message.into());
        let mailbox = ExecError::CommandFailed {
            code: Some(1),
            stderr: format!("{message}\n"),
        };
        assert!(agent_refused(&grpc) && agent_refused(&mailbox), "{message}");
        assert!(!manager_unreachable(&grpc), "{message}");
    }

    let gone = ExecError::Agent("Agent disconnected.".into());
    assert!(!agent_refused(&gone));
    assert!(manager_unreachable(&gone));
    assert!(!manager_unreachable(&ExecError::CommandFailed {
        code: Some(1),
        stderr: "Error: no such service: web".into(),
    }));
}

#[laravel::test]
async fn followers_move_to_a_new_leader_only_when_the_leader_changed(_app: Application) -> laravel::Result<()> {
    let owner = user("a@example.com").await?;
    let old = member(&owner, "m1", "manager", true).await?;
    let new = member(&owner, "m2", "manager", true).await?;
    member(&owner, "m3", "manager", true).await?;
    let mut worker = member(&owner, "w1", "worker", true).await?;
    follow(&mut worker, old.id).await?;
    let led_by = |leader: &str| {
        ["m1", "m2", "m3"]
            .map(|id| node(id, NodeRole::Manager, "", id == leader))
            .to_vec()
    };
    let state = serde_json::to_string(&SwarmOverview {
        nodes: led_by("m1"),
        ..SwarmOverview::default()
    })
    .unwrap();
    create!(SwarmSnapshot {
        server_id: old.id,
        state: Some(state.as_str()),
        synced_at: Some(laravel::now()),
    })
    .await?;

    follow_new_leader(&old, &led_by("m1")).await?;
    assert_eq!(pointer(&worker).await?, Some(old.id));

    follow_new_leader(&old, &led_by("m2")).await?;
    assert_eq!(pointer(&worker).await?, Some(new.id));
    assert_eq!(pointer(&old).await?, Some(old.id));
    Ok(())
}
