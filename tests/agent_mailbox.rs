use std::time::Duration;

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, User};
use app::services::agent::session::append_output;
use app::services::log_files::{self, LogKind};
use app::services::server::executor::{Output, ServerExecutor};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

#[path = "../database/migrations/2026_12_26_000200_encrypt_agent_command_payloads.rs"]
mod encrypt_payloads;

/// A server with a live agent whose link this process does not hold, so commands are queued.
async fn server(tag: &str) -> laravel::Result<Server> {
    let owner = create!(User {
        name: "Owner",
        email: format!("{tag}@example.com"),
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "mailbox-node",
        host: "10.0.0.2",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    Ok(server)
}

async fn stored_payload(id: u64) -> laravel::Result<String> {
    let id = i64::try_from(id).unwrap_or_default();
    let payload = laravel::db::transaction(async |tx| {
        tx.query("SELECT payload FROM agent_commands WHERE id = $1")
            .bind(id)
            .scalar::<String>()
            .await
    })
    .await?;
    Ok(payload.expect("command row"))
}

/// Answers the next queued command the way the process holding the agent link would.
async fn answer(server_id: u64, exit: i32, stdout: &str) -> laravel::Result<()> {
    loop {
        let pending = AgentCommand::query()
            .filter(AgentCommand::server_id.eq(server_id))
            .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
            .first()
            .await?;
        if let Some(mut command) = pending {
            let log_path = LogKind::AgentCommand.path(command.id);
            log_files::write(&log_path, &append_output(None, stdout)).await?;
            update!(command {
                status: AgentCommandStatus::Succeeded,
                exit_code: Some(exit),
                log_path: Some(log_path.as_str()),
            })
            .await?;
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn run_answered(server: &Server, exit: i32, stdout: &str) -> laravel::Result<Result<Output, String>> {
    let executor = ServerExecutor::new(server).expect("a live agent");
    let run = executor.exec("docker", &["ps"], &[], Duration::from_secs(30));
    let (result, answered) = tokio::join!(run, answer(server.id, exit, stdout));
    answered?;
    Ok(result)
}

#[laravel::test]
async fn queued_payloads_are_encrypted_at_rest(_app: Application) -> laravel::Result<()> {
    let server = server("encrypted").await?;
    let executor = ServerExecutor::new(&server).expect("a live agent");
    let run = executor.exec("tee", &["/tmp/x"], b"TOKEN=hunter2", Duration::from_secs(30));
    let (result, answered) = tokio::join!(run, answer(server.id, 0, ""));
    answered?;
    assert_eq!(result.map(|output| output.code), Ok(0));

    let command = AgentCommand::query().first().await?.expect("command row");
    assert!(command.payload.contains("hunter2"));
    assert!(!stored_payload(command.id).await?.contains("hunter2"));
    Ok(())
}

#[laravel::test]
async fn binary_stdin_is_refused_instead_of_altered(_app: Application) -> laravel::Result<()> {
    let server = server("binary").await?;
    let executor = ServerExecutor::new(&server).expect("a live agent");

    let error = executor
        .upload("/tmp/archive.zip", vec![0x50, 0x4b, 0xff, 0x00])
        .await
        .expect_err("binary input");

    assert!(error.contains("Binary input"), "{error}");
    assert!(AgentCommand::query().first().await?.is_none());
    Ok(())
}

#[laravel::test]
async fn truncated_output_is_never_a_successful_result(_app: Application) -> laravel::Result<()> {
    let server = server("truncated").await?;
    let big = "x".repeat(300 * 1024);

    let error = run_answered(&server, 0, &big).await?.expect_err("lost output");
    assert!(error.contains("256 KiB") && error.contains("45056 bytes"), "{error}");

    let failed = run_answered(&server, 1, &big).await?.expect("the exit code survives");
    assert_eq!(failed.code, 1);
    assert!(String::from_utf8_lossy(&failed.stderr).starts_with("Command output exceeded"));

    let whole = run_answered(&server, 0, "web\n").await?.expect("small output");
    assert_eq!(whole.stdout, b"web\n");
    Ok(())
}

#[laravel::test]
async fn plain_payloads_are_encrypted_by_the_migration(_app: Application) -> laravel::Result<()> {
    let server = server("legacy").await?;
    let command = create!(AgentCommand {
        server_id: server.id,
        kind: "ping",
        payload: "{}",
    })
    .await?;
    let plain = r#"{"kind":"ping"}"#;
    let id = i64::try_from(command.id).unwrap_or_default();
    laravel::db::transaction(async |tx| {
        tx.query("UPDATE agent_commands SET payload = $1 WHERE id = $2")
            .bind(plain)
            .bind(id)
            .statement()
            .await
    })
    .await?;

    // Twice: an encrypted row is left alone.
    for _ in 0..2 {
        laravel::db::transaction(async |tx| encrypt_payloads::migrate(tx).await).await?;
    }

    assert_ne!(stored_payload(command.id).await?, plain);
    let read = AgentCommand::query().find_or_fail(command.id).await?;
    assert_eq!(read.payload.as_str(), plain);
    Ok(())
}
