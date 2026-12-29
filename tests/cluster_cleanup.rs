//! Cleanup across a Swarm, over a manager and workers answered by fake agents that predate
//! `RunTask`, so the panel runs the steps itself. No Docker runs.

use app::models::server_cleanup::ServerCleanupRun;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, AuditLog, Server, ServerStatus, ServerTransport, User,
};
use app::services::log_files::{self, LogKind};
use app::services::server::executor::TASKS_UNSUPPORTED;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn member(owner: &User, name: &str, role: &str, cluster: &str) -> laravel::Result<Server> {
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
        swarm_cluster_id: Some(cluster),
    })
    .await?;
    Ok(server)
}

/// Answers every queued command; volume prunes on `broken` fail.
async fn answering<T>(broken: Option<u64>, work: impl IntoFuture<Output = T>) -> laravel::Result<T> {
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let task = command.kind == "task";
                let prunes_volumes = command.payload.contains("volume") && command.payload.contains("prune");
                let fails = prunes_volumes && broken == Some(command.server_id);
                let fails = fails || task;
                let output = if task {
                    TASKS_UNSUPPORTED
                } else if fails {
                    "daemon is busy"
                } else if prunes_volumes {
                    "Total reclaimed space: 2kB"
                } else {
                    ""
                };
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, output).await?;
                update!(command {
                    status: if fails {
                        AgentCommandStatus::Failed
                    } else {
                        AgentCommandStatus::Succeeded
                    },
                    exit_code: Some(i32::from(fails)),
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

#[laravel::test]
async fn every_online_node_is_cleaned_and_the_rest_are_reported(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let manager = member(&owner, "manager-1", "manager", "c1").await?;
    let worker = member(&owner, "worker-1", "worker", "c1").await?;
    let mut offline = member(&owner, "worker-2", "worker", "c1").await?;
    update!(offline {
        status: ServerStatus::Offline,
    })
    .await?;
    let mut unreachable = member(&owner, "worker-3", "worker", "c1").await?;
    update!(unreachable {
        agent_status: AgentStatus::Disconnected,
    })
    .await?;
    let elsewhere = member(&owner, "other-cluster", "manager", "c2").await?;

    let response = answering(
        None,
        app.post(format!("/servers/{}/cleanup/cluster", worker.id))
            .acting_as(&owner)
            .json(json!({ "targets": ["volumes"] })),
    )
    .await?;

    response
        .assert_ok()
        .assert_json_path("reclaimed_bytes", 4000)
        .assert_json_path("nodes.0.server_id", manager.id)
        .assert_json_path("nodes.0.run.status", "succeeded")
        .assert_json_path("nodes.0.warning", json!(null))
        .assert_json_path("nodes.1.server_id", worker.id)
        .assert_json_path("nodes.1.run.status", "succeeded")
        .assert_json_path("nodes.2.server_id", offline.id)
        .assert_json_path("nodes.2.run", json!(null))
        .assert_json_path("nodes.2.warning", "Skipped because the server is not online.")
        .assert_json_path("nodes.3.server_id", unreachable.id)
        .assert_json_path("nodes.3.run.status", "failed")
        .assert_json_path("nodes.3.warning", "Agent is not connected.");

    let runs = ServerCleanupRun::query().get().await?;
    assert_eq!(runs.len(), 3);
    assert!(
        runs.iter()
            .all(|run| run.server_id != elsewhere.id && run.server_id != offline.id)
    );
    let sent = AgentCommand::query().get().await?;
    assert!(
        sent.iter()
            .filter(|command| command.payload.contains("volume") && command.payload.contains("prune"))
            .all(|command| !command.payload.contains("--all")),
        "named volumes must be kept"
    );
    Ok(())
}

#[laravel::test]
async fn a_node_whose_prune_fails_does_not_stop_the_others(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let manager = member(&owner, "manager-1", "manager", "c1").await?;
    let worker = member(&owner, "worker-1", "worker", "c1").await?;

    let response = answering(
        Some(manager.id),
        app.post(format!("/servers/{}/cleanup/cluster", manager.id))
            .acting_as(&owner)
            .json(json!({ "targets": ["volumes"] })),
    )
    .await?;

    response
        .assert_ok()
        .assert_json_path("nodes.0.run.status", "failed")
        .assert_json_path("nodes.1.server_id", worker.id)
        .assert_json_path("nodes.1.run.status", "succeeded")
        .assert_json_path("reclaimed_bytes", 2000);

    let details: Vec<String> = AuditLog::query()
        .filter(AuditLog::action.eq("server.cleanup_run"))
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter_map(|log| log.metadata)
        .collect();
    assert_eq!(details.len(), 2);
    assert!(details[0].contains("volumes (failed)"), "{}", details[0]);
    assert!(details[1].contains("volumes (succeeded)"), "{}", details[1]);
    Ok(())
}

#[laravel::test]
async fn cluster_cleanup_needs_a_swarm_and_access(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let manager = member(&owner, "manager-1", "manager", "c1").await?;
    let alone = create!(Server {
        user_id: owner.id,
        name: "alone",
        host: "10.0.0.8",
    })
    .await?;

    app.post(format!("/servers/{}/cleanup/cluster", manager.id))
        .acting_as(&other)
        .json(json!({ "targets": ["images"] }))
        .await
        .assert_forbidden();
    app.post(format!("/servers/{}/cleanup/cluster", alone.id))
        .acting_as(&owner)
        .json(json!({ "targets": ["images"] }))
        .await
        .assert_unprocessable();
    Ok(())
}
