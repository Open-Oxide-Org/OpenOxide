//! A command outlives the link that started it: the host buffers its output and the panel rejoins
//! it by id once the host has dialed back.

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use app::models::{AgentCommand, AgentCommandStatus, Server, User};
use app::services::agent::AgentRegistry;
use app::services::agent::commands::CommandKind;
use app::services::server::executor::ServerExecutor;
use host_runner::service::{HostConfig, HostService};
use laravel::model::create;
use laravel::testing::prelude::*;
use support::{eventually, panel_listener, spawn_host, wait_until_live};

fn shell_host() -> HostConfig {
    HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    }
}

async fn linked() -> laravel::Result<(Server, support::Host)> {
    let user = create!(User {
        name: "Detached Owner",
        email: "detached@example.com",
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "edge",
        host: "192.0.2.10",
        agent_token: Some("s3cret"),
    })
    .await?;
    let address = panel_listener().await;
    let power = spawn_host(address, server.id, "edge-1", shell_host()).await;
    Ok((wait_until_live(server.id).await, power))
}

/// Cuts the live link and waits for the host to dial back.
async fn drop_link(server_id: u64) -> laravel::Result<()> {
    let registry = laravel::resolve::<AgentRegistry>().await?;
    registry.disconnect(server_id);
    let registry = &registry;
    eventually("old link gone", || async move { !registry.is_connected(server_id) }).await;
    eventually("host linked again", || async move { registry.is_connected(server_id) }).await;
    Ok(())
}

fn script(dir: &Path) -> String {
    let dir = dir.display();
    format!("echo before; touch {dir}/started; while [ ! -e {dir}/go ]; do sleep 0.05; done; echo after")
}

#[laravel::test]
async fn a_running_command_survives_a_dropped_link(_app: Application) -> laravel::Result<()> {
    let (server, _power) = linked().await?;
    let dir = tempfile::tempdir()?;
    let executor = ServerExecutor::new(&server).unwrap().script_executor().await.unwrap();
    let command = script(dir.path());
    let running = tokio::spawn(async move { executor.run("sh", ["-c", command.as_str()]).await });
    let started = dir.path().join("started");
    let started = &started;
    eventually("command started", || async move { started.exists() }).await;

    drop_link(server.id).await?;
    std::fs::write(dir.path().join("go"), "")?;

    let output = running.await.unwrap().expect("the command completes after re-attach");
    assert_eq!(output.stdout, "before\nafter\n");
    Ok(())
}

#[laravel::test]
async fn a_mailbox_command_is_adopted_by_the_next_link(_app: Application) -> laravel::Result<()> {
    let (server, _power) = linked().await?;
    let dir = tempfile::tempdir()?;
    let payload = serde_json::to_string(&CommandKind::Script {
        script: script(dir.path()),
        stdin: None,
    })?;
    let command = create!(AgentCommand {
        server_id: server.id,
        kind: "script",
        payload: payload.as_str(),
    })
    .await?;
    let id = command.id;
    let started = dir.path().join("started");
    let started = &started;
    eventually("command started", || async move { started.exists() }).await;

    drop_link(server.id).await?;
    assert!(
        !AgentCommand::query().find_or_fail(id).await?.status.is_finished(),
        "a dropped link does not fail a command the host keeps running"
    );
    std::fs::write(dir.path().join("go"), "")?;

    eventually("command finished", || async move {
        AgentCommand::query()
            .find_or_fail(id)
            .await
            .unwrap()
            .status
            .is_finished()
    })
    .await;
    let done = AgentCommand::query().find_or_fail(id).await?;
    assert_eq!((done.status, done.exit_code), (AgentCommandStatus::Succeeded, Some(0)));
    assert_eq!(done.output().await, "before\nafter\n");
    Ok(())
}

#[laravel::test]
async fn abandoning_a_detached_command_kills_it_on_the_host(_app: Application) -> laravel::Result<()> {
    let (server, _power) = linked().await?;
    let dir = tempfile::tempdir()?;
    let pid_file = dir.path().join("pid");
    let executor = ServerExecutor::new(&server).unwrap().script_executor().await.unwrap();
    let command = format!("echo $$ > {}; sleep 30", pid_file.display());
    let running = tokio::spawn(async move { executor.run("sh", ["-c", command.as_str()]).await });
    let pid_file = &pid_file;
    eventually("command started", || async move {
        std::fs::read_to_string(pid_file).is_ok_and(|pid| pid.ends_with('\n'))
    })
    .await;
    let process = Path::new("/proc").join(std::fs::read_to_string(pid_file)?.trim());

    running.abort();

    let process = &process;
    eventually("process killed", || async move { !process.exists() }).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    Ok(())
}

fn short_reattach() -> Application {
    app::testing::configure()
        .with_env("AGENT_REATTACH_TIMEOUT_SECS", "1")
        .create()
}

/// The panel gives up on a partitioned host, which is still running the command.
#[laravel::test(app = short_reattach)]
async fn a_command_given_up_on_is_cancelled_once_the_host_is_back(_app: Application) -> laravel::Result<()> {
    let user = create!(User {
        name: "Partition Owner",
        email: "partition@example.com",
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "edge",
        host: "192.0.2.11",
        agent_token: Some("s3cret"),
    })
    .await?;
    let address = panel_listener().await;
    let service = Arc::new(HostService::new(Default::default(), shell_host()));
    let key = support::pair(server.id).await;
    let power = support::run_host(address.clone(), key.clone(), service.clone());
    let server = wait_until_live(server.id).await;

    let dir = tempfile::tempdir()?;
    let pid_file = dir.path().join("pid");
    let executor = ServerExecutor::new(&server).unwrap().script_executor().await.unwrap();
    let command = format!("echo $$ > {}; sleep 30", pid_file.display());
    let running = tokio::spawn(async move { executor.run("sh", ["-c", command.as_str()]).await });
    let pid_file = &pid_file;
    eventually("command started", || async move {
        std::fs::read_to_string(pid_file).is_ok_and(|pid| pid.ends_with('\n'))
    })
    .await;
    let process = Path::new("/proc").join(std::fs::read_to_string(pid_file)?.trim());

    power.power_off();
    assert!(running.await.unwrap().is_err(), "the panel gives up on the link");
    assert!(process.exists(), "nothing could reach the host yet");

    let _power = support::run_host(address, key, service);
    let process = &process;
    eventually("process killed", || async move { !process.exists() }).await;
    Ok(())
}
