//! One Swarm operation at a time per cluster, whichever of its servers it goes through.

use std::time::Duration;

use app::events::SwarmOperationChanged;
use app::jobs::{RunSwarmOperation, SwarmOperation};
use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerStatus, ServerTransport, User};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::ToSpan;
use laravel::{broadcast, cache};

const BUSY: &str = "Another operation is changing this Swarm cluster. Retry when it finishes.";

async fn owner(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "User",
        email: email,
        password: "password123",
    })
    .await
}

async fn member(owner: &User, name: &str, cluster: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: "10.0.0.1",
        status: ServerStatus::Online,
        transport: ServerTransport::Agent,
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_node_id: Some(name),
        swarm_cluster_id: Some(cluster),
    })
    .await?;
    Ok(server)
}

fn run(owner: &User, operation: SwarmOperation) -> RunSwarmOperation {
    RunSwarmOperation {
        operation_id: "op".into(),
        user_id: owner.id,
        cluster_id: None,
        operation,
    }
}

fn leave(server: &Server) -> SwarmOperation {
    SwarmOperation::Leave {
        server_id: server.id,
        force: true,
    }
}

async fn commands(server: &Server) -> laravel::Result<usize> {
    Ok(AgentCommand::query()
        .filter(AgentCommand::server_id.eq(server.id))
        .get()
        .await?
        .len())
}

/// A refused operation still reads its servers to refresh their snapshot; fails those reads at once
/// and returns whether anything would have changed the cluster.
async fn refused(operation: RunSwarmOperation, servers: &[&Server]) -> laravel::Result<bool> {
    let ids: Vec<u64> = servers.iter().map(|server| server.id).collect();
    let answering = async {
        loop {
            for mut command in AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?
            {
                if ids.contains(&command.server_id) {
                    update!(command {
                        status: AgentCommandStatus::Failed,
                        exit_code: Some(1),
                        finished_at: Some(laravel::now()),
                    })
                    .await?;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    tokio::select! {
        done = operation.handle() => done?,
        stopped = answering => stopped?,
    }

    let sent = AgentCommand::query().get().await?;
    Ok(sent.into_iter().any(|command| {
        let payload = command.payload.into_inner();
        ids.contains(&command.server_id) && (payload.contains("\"leave\"") || payload.contains("\"join\""))
    }))
}

/// Returns once `server` is sent a command, which only an operation holding its locks does.
async fn started(server: &Server) -> laravel::Result<()> {
    while commands(server).await? == 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

#[laravel::test]
async fn a_second_operation_on_a_busy_cluster_is_refused_until_the_first_ends(
    _app: Application,
) -> laravel::Result<()> {
    let user = owner("cluster-busy@example.com").await?;
    let first = member(&user, "m1", "c1").await?;
    let second = member(&user, "m2", "c1").await?;
    let broadcasts = broadcast::fake();

    // Nothing answers the first operation's command, so it stays in flight until dropped.
    let running = run(&user, leave(&first)).handle();
    let overlapping = async {
        started(&first).await?;
        refused(run(&user, leave(&second)), &[&second]).await
    };
    let changed = tokio::select! {
        done = running => panic!("the first operation ended early: {done:?}"),
        changed = overlapping => changed?,
    };

    assert!(!changed);
    broadcasts.assert_broadcasted_where::<SwarmOperationChanged>(|event| {
        event.payload["phase"] == "failed" && event.payload["code"] == "server_busy" && event.payload["message"] == BUSY
    });

    // Dropping the first operation, as a job timeout does, frees its cluster.
    let lock = cache::lock("swarm.cluster.c1", 1.minutes())?;
    for _ in 0..50 {
        if !lock.is_locked().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the cluster stayed locked");
}

#[laravel::test]
async fn a_busy_cluster_refuses_moves_into_and_out_of_it(_app: Application) -> laravel::Result<()> {
    let user = owner("cluster-move@example.com").await?;
    let inside = member(&user, "m1", "c1").await?;
    let outside = member(&user, "m2", "c2").await?;
    let held = cache::lock("swarm.cluster.c1", 1.minutes())?;
    assert!(held.acquire().await?);
    let broadcasts = broadcast::fake();

    for (server, manager) in [(&inside, &outside), (&outside, &inside)] {
        let join = SwarmOperation::Join {
            server_id: server.id,
            manager_server_id: manager.id,
            role: os::docker::core::types::SwarmRole::Worker,
            moving: true,
        };
        assert!(!refused(run(&user, join), &[server, manager]).await?);
    }

    broadcasts.assert_broadcasted_where::<SwarmOperationChanged>(|event| event.payload["message"] == BUSY);
    // A refused move gives back the lock it did get.
    assert!(cache::lock("swarm.cluster.c2", 1.minutes())?.acquire().await?);
    Ok(())
}

#[laravel::test]
async fn another_cluster_is_not_blocked(_app: Application) -> laravel::Result<()> {
    let user = owner("cluster-other@example.com").await?;
    let other = member(&user, "m2", "c2").await?;
    let held = cache::lock("swarm.cluster.c1", 1.minutes())?;
    assert!(held.acquire().await?);

    let running = run(&user, leave(&other)).handle();
    tokio::select! {
        done = running => panic!("the operation never reached the server: {done:?}"),
        reached = started(&other) => reached?,
    }
    Ok(())
}
