//! The join preflight must tell a closed port from a probe that could not run.

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerStatus, ServerTransport, User};
use app::services::log_files::{self, LogKind};
use app::services::swarm::preflight;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn agent_server() -> laravel::Result<Server> {
    let owner = create!(User {
        name: "Operator",
        email: "probe@example.com",
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "worker-1",
        host: "10.0.0.9",
    })
    .await?;
    update!(server {
        transport: ServerTransport::Agent,
        status: ServerStatus::Online,
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
    })
    .await?;
    Ok(server)
}

/// Runs the preflight against a fake agent whose `nc` exits with `nc_exit`.
async fn preflight_with(nc_exit: i32) -> laravel::Result<Result<Vec<String>, String>> {
    let server = agent_server().await?;
    let answers = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let (code, output) = if command.payload.contains("\"version\"") {
                    (0, json!({ "Server": { "Version": "29.1.0" } }).to_string())
                } else if command.payload.contains("'nc'") {
                    (nc_exit, String::new())
                } else {
                    (0, String::new())
                };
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
    tokio::select! {
        result = preflight(&server, "10.0.0.1") => Ok(result),
        stopped = answers => {
            stopped?;
            unreachable!()
        }
    }
}

#[laravel::test]
async fn an_open_port_passes_without_warnings(_app: Application) -> laravel::Result<()> {
    assert_eq!(preflight_with(0).await?, Ok(Vec::new()));
    Ok(())
}

#[laravel::test]
async fn a_closed_port_stops_the_join(_app: Application) -> laravel::Result<()> {
    let error = preflight_with(1).await?.expect_err("blocked");
    assert!(error.contains("cannot reach 10.0.0.1:2377"), "{error}");
    Ok(())
}

#[laravel::test]
async fn a_missing_probe_tool_only_warns(_app: Application) -> laravel::Result<()> {
    let warnings = preflight_with(127).await?.expect("not blocked");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Could not check"), "{warnings:?}");
    Ok(())
}
