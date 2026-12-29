//! The live process view through a real in-process host, and who may ask.

mod support;

use std::process::{Command, Stdio};
use std::time::Duration;

use app::models::{Server, ServerTransport, User};
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{panel_listener, spawn_host, wait_until_live};

async fn server_of(owner: &User, transport: ServerTransport) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: transport,
    })
    .await
}

fn kill_body(name: &str, start_id: u64) -> Value {
    json!({ "signal": "kill", "name": name, "start_id": start_id })
}

#[laravel::test]
async fn processes_are_only_for_those_who_administer_the_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = server_of(&owner, ServerTransport::Agent).await?;
    let base = format!("/servers/{}/processes", server.id);

    app.get(base.as_str()).acting_as(&other).await.assert_forbidden();
    app.post(format!("{base}/4242/signal"))
        .acting_as(&other)
        .json(kill_body("node", 1))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn init_is_never_signalled(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner, ServerTransport::Ssh).await?;

    for pid in [0, 1] {
        app.post(format!("/servers/{}/processes/{pid}/signal", server.id))
            .acting_as(&owner)
            .json(kill_body("systemd", 1))
            .await
            .assert_forbidden();
    }

    Ok(())
}

#[laravel::test]
async fn a_server_without_a_connected_agent_asks_for_one(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;

    for transport in [ServerTransport::Ssh, ServerTransport::Auto] {
        let server = server_of(&owner, transport).await?;
        app.get(format!("/servers/{}/processes", server.id))
            .acting_as(&owner)
            .await
            .assert_status(409)
            .assert_see("agent_required");
    }

    Ok(())
}

#[laravel::test]
async fn a_live_host_lists_and_kills_its_processes(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = server_of(&owner, ServerTransport::Auto).await?;
    update!(server {
        transport: ServerTransport::Agent
    })
    .await?;
    let panel = panel_listener().await;
    let _host = spawn_host(panel, server.id, "procs-1", HostConfig::default()).await;
    wait_until_live(server.id).await;

    // Busy, so the cap on a crowded machine keeps it.
    let mut child = Command::new("yes").stdout(Stdio::null()).spawn()?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let listed = app
        .get(format!("/servers/{}/processes", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert!(listed["processes"].as_array().unwrap().len() <= 1000);
    let sleeper = listed["processes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|process| process["pid"] == child.id())
        .expect("the child is listed")
        .clone();

    let signal = format!("/servers/{}/processes/{}/signal", server.id, child.id());
    app.post(signal.as_str())
        .acting_as(&owner)
        .json(kill_body("yes", 1))
        .await
        .assert_status(409);
    app.post(signal.as_str())
        .acting_as(&owner)
        .json(kill_body("yes", sleeper["start_id"].as_u64().unwrap()))
        .await
        .assert_status(204);
    assert!(!child.wait()?.success());

    // A process carrying a critical service's name is warned about, not refused.
    let mut named = Command::new("sh")
        .args(["-c", "printf dockerd > /proc/$$/comm; read line"])
        .stdin(Stdio::piped())
        .spawn()?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", named.id()))?;
    let start_id = os::process::table::parse_pid_stat(&stat)
        .expect("a readable stat")
        .start_ticks;
    app.post(format!("/servers/{}/processes/{}/signal", server.id, named.id()))
        .acting_as(&owner)
        .json(kill_body("dockerd", start_id))
        .await
        .assert_status(204);
    assert!(!named.wait()?.success());

    Ok(())
}
