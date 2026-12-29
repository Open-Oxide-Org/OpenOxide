//! Cleanup is handed to the agent as one task; an older agent gets the steps one by one. No test
//! gives a real host anything to prune.

mod support;

use app::models::server_cleanup::{CleanupStatus, CleanupTarget, CleanupTrigger};
use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerTransport, User};
use app::services::log_files::{self, LogKind};
use app::services::server::cleanup::{CleanupOutcome, run_cleanup};
use app::services::server::tasks::{HostCall, HostCallError};
use host_runner::service::HostConfig;
use host_tasks::{CleanupServer, TaskEvent};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{panel_listener, spawn_host, wait_until_live};

async fn server() -> laravel::Result<Server> {
    let user = User::factory().create().await?;
    create!(Server {
        user_id: user.id,
        name: "edge",
        host: "192.0.2.30",
        agent_token: Some("s3cret"),
    })
    .await
}

/// Linked, but by another process: commands go through the mailbox, as from a queue worker.
async fn linked_elsewhere() -> laravel::Result<Server> {
    let mut server = server().await?;
    update!(server {
        transport: ServerTransport::Agent,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    Ok(server)
}

/// Runs a volume cleanup, answering each queued `task` command with `output` and `exit`.
async fn cleaned_by(server: &Server, output: &str, exit: i32) -> laravel::Result<CleanupOutcome> {
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                assert_eq!(command.kind, "task", "the panel ran a step itself");
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, output).await?;
                update!(command {
                    status: if exit == 0 {
                        AgentCommandStatus::Succeeded
                    } else {
                        AgentCommandStatus::Failed
                    },
                    exit_code: Some(exit),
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
        outcome = run_cleanup(server, &[CleanupTarget::Volumes], CleanupTrigger::Manual) => {
            outcome.map_err(|error| laravel::Error::msg(error.to_string()))
        }
        stopped = answers => {
            stopped?;
            unreachable!()
        }
    }
}

#[laravel::test]
async fn one_dispatch_records_what_the_host_reports(_app: Application) -> laravel::Result<()> {
    let server = linked_elsewhere().await?;
    let usage =
        r#"{"total_count":1,"active_count":0,"size_bytes":5,"reclaimable_bytes":5,"reclaimable_percent":100.0}"#;
    let output = format!(
        "{{\"event\":\"step\",\"message\":\"Pruning volumes\"}}\n\
         {{\"event\":\"done\",\"report\":{{\"targets\":[{{\"target\":\"volumes\",\"status\":\"succeeded\",\
         \"reclaimed_bytes\":2000,\"detail\":null}}],\"disk_usage\":{{\"images\":{usage},\"containers\":{usage},\
         \"volumes\":{usage},\"build_cache\":{usage}}}}}}}\n"
    );

    let outcome = cleaned_by(&server, &output, 0).await?;

    assert_eq!(outcome.run.run.status, CleanupStatus::Succeeded);
    assert_eq!(outcome.run.run.reclaimed_bytes, 2000);
    assert_eq!(outcome.run.log.error, None);
    assert_eq!(outcome.disk_usage.unwrap().volumes.size_bytes, 5);
    assert_eq!(AgentCommand::query().get().await?.len(), 1);
    Ok(())
}

/// The host may have started pruning, so the panel must not prune again.
#[laravel::test]
async fn a_task_that_fails_on_the_host_is_not_run_again(_app: Application) -> laravel::Result<()> {
    let server = linked_elsewhere().await?;

    let outcome = cleaned_by(&server, "timeout", 1).await?;

    assert_eq!(outcome.run.run.status, CleanupStatus::Failed);
    let error = outcome.run.log.error.unwrap_or_default();
    assert!(error.contains("timeout"), "{error}");
    assert_eq!(AgentCommand::query().get().await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn a_linked_host_streams_the_task_without_the_mailbox(_app: Application) -> laravel::Result<()> {
    let server = server().await?;
    let address = panel_listener().await;
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let _power = spawn_host(address, server.id, "edge-1", config).await;
    let server = wait_until_live(server.id).await;
    let task = CleanupServer {
        targets: Vec::new(),
        proxy_container: "proxy".into(),
    };

    let mut seen = Vec::new();
    let report = task
        .on(&server)
        .on_event(|event| seen.push(event.clone()))
        .await
        .map_err(laravel::Error::msg)?;

    assert!(report.targets.is_empty());
    assert!(matches!(seen.first(), Some(TaskEvent::Step { .. })), "{seen:?}");
    assert!(matches!(seen.last(), Some(TaskEvent::Done { .. })), "{seen:?}");
    assert!(AgentCommand::query().get().await?.is_empty());
    Ok(())
}

#[laravel::test]
async fn a_call_is_not_stored_for_the_host_unless_it_says_so(_app: Application) -> laravel::Result<()> {
    let server = linked_elsewhere().await?;
    let task = CleanupServer {
        targets: Vec::new(),
        proxy_container: "proxy".into(),
    };

    // Run from here instead, where nothing answers its commands.
    let done = task.on(&server).timeout(std::time::Duration::from_millis(500)).await;

    assert!(matches!(done, Err(HostCallError::TimedOut(_))), "{done:?}");
    let stored = AgentCommand::query().get().await?;
    assert!(stored.iter().all(|command| command.kind != "task"), "{stored:?}");
    Ok(())
}
