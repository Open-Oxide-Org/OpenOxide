//! What the pages and the mobile stream are told as agent links come and go.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use app::events::AgentStatusChanged;
use app::models::{AgentStatus, Server, ServerStatus, ServerTransport, User};
use app::services::agent::AgentRegistry;
use host_runner::service::HostConfig;
use laravel::broadcast::{self, BroadcastFake};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{eventually, spawn_host, tunnel_listener, wait_until_live};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn frequent_heartbeats() -> Application {
    app::testing::configure()
        .with_envs([("OPENOXIDE_AGENT_HEARTBEAT_WRITE_SECONDS", "1")])
        .create()
}

async fn server(name: &str, token: Option<&str>) -> laravel::Result<Server> {
    let user = User::factory().create().await?;
    create!(Server {
        user_id: user.id,
        name: name,
        host: "192.168.56.30",
        agent_token: token,
    })
    .await
}

async fn fresh(id: u64) -> Server {
    Server::query().find_or_fail(id).await.unwrap()
}

/// The `agent.status` values sent for a server, oldest first.
fn announced(broadcasts: &BroadcastFake, server_id: u64) -> Vec<String> {
    broadcasts
        .broadcasted::<AgentStatusChanged>()
        .into_iter()
        .filter(|sent| sent.channels == [format!("private-servers.{server_id}")])
        .filter_map(|sent| sent.payload["status"].as_str().map(str::to_string))
        .collect()
}

#[laravel::test]
async fn connecting_and_dropping_an_agent_are_broadcast(_app: Application) -> laravel::Result<()> {
    let broadcasts = broadcast::fake();
    let id = server("agent-managed", Some("s3cret")).await?.id;
    let mut ssh_only = server("ssh-only", None).await?;
    update!(ssh_only {
        status: ServerStatus::Online
    })
    .await?;

    let panel = tunnel_listener().await;
    let power_off = spawn_host(panel, format!("{id}.s3cret"), "host-1", HostConfig::default());
    let connected = wait_until_live(id).await;
    assert!(connected.last_heartbeat_at.is_some());
    assert_eq!(connected.shown_status(), ServerStatus::Online);
    eventually("the connection is announced", || {
        let sent = announced(&broadcasts, id);
        async move { sent == ["connected"] }
    })
    .await;

    let _ = power_off.send(());
    eventually("the drop is announced", || {
        let sent = announced(&broadcasts, id);
        async move { sent == ["connected", "disconnected"] }
    })
    .await;
    let dropped = fresh(id).await;
    assert_eq!(dropped.agent_status, AgentStatus::Disconnected);
    assert_eq!(dropped.shown_status(), ServerStatus::Offline);

    let untouched = fresh(ssh_only.id).await;
    assert_eq!(untouched.shown_status(), ServerStatus::Online);
    assert!(announced(&broadcasts, ssh_only.id).is_empty());
    Ok(())
}

#[laravel::test]
async fn a_replaced_link_closing_late_leaves_the_new_one_connected(_app: Application) -> laravel::Result<()> {
    let broadcasts = broadcast::fake();
    let id = server("redialed", Some("s3cret")).await?.id;
    let panel = tunnel_listener().await;

    let old = spawn_host(panel.clone(), format!("{id}.s3cret"), "old", HostConfig::default());
    wait_until_live(id).await;
    let _new = spawn_host(panel, format!("{id}.s3cret"), "new", HostConfig::default());
    eventually("the new link took over", || async move {
        fresh(id).await.agent_instance_id.as_deref() == Some("new")
    })
    .await;
    let _ = old.send(());
    tokio::time::sleep(Duration::from_secs(1)).await;

    let server = fresh(id).await;
    assert_eq!(server.agent_status, AgentStatus::Connected);
    assert!(laravel::resolve::<AgentRegistry>().await?.is_connected(id));
    assert!(!announced(&broadcasts, id).contains(&"disconnected".to_string()));
    Ok(())
}

#[laravel::test(app = frequent_heartbeats)]
async fn a_heartbeat_takes_back_an_unreachable_mark(_app: Application) -> laravel::Result<()> {
    let broadcasts = broadcast::fake();
    let id = server("slow-host", Some("s3cret")).await?.id;
    let panel = tunnel_listener().await;
    let _power = spawn_host(panel, format!("{id}.s3cret"), "host-1", HostConfig::default());
    let mut marked = wait_until_live(id).await;

    // What the scheduler's heartbeat check writes, from outside the session.
    update!(marked {
        agent_status: AgentStatus::Unreachable
    })
    .await?;

    let mut waited = 0;
    while fresh(id).await.agent_status != AgentStatus::Connected {
        waited += 1;
        assert!(waited < 250, "the next heartbeat should restore the agent");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eventually("the recovery is announced", || {
        let sent = announced(&broadcasts, id);
        async move { sent == ["connected", "connected"] }
    })
    .await;
    Ok(())
}

/// Forwards to the panel until `silent`, then swallows everything while keeping both sockets open,
/// as a host that lost power does.
async fn severable_path(panel: String, silent: Arc<AtomicBool>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((host, _)) = listener.accept().await {
            let Ok(upstream) = TcpStream::connect(&panel).await else {
                return;
            };
            let (host_read, host_write) = host.into_split();
            let (panel_read, panel_write) = upstream.into_split();
            tokio::spawn(forward(host_read, panel_write, silent.clone()));
            tokio::spawn(forward(panel_read, host_write, silent.clone()));
        }
    });
    address
}

async fn forward(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    silent: Arc<AtomicBool>,
) {
    let mut buffer = [0u8; 8192];
    while let Ok(read @ 1..) = from.read(&mut buffer).await {
        if !silent.load(Ordering::SeqCst) && to.write_all(&buffer[..read]).await.is_err() {
            return;
        }
    }
}

#[laravel::test]
async fn a_host_that_goes_silent_is_announced_within_half_a_minute(_app: Application) -> laravel::Result<()> {
    let broadcasts = broadcast::fake();
    let id = server("powered-off", Some("s3cret")).await?.id;
    let silent = Arc::new(AtomicBool::new(false));
    let path = severable_path(tunnel_listener().await, silent.clone()).await;
    let _power = spawn_host(path, format!("{id}.s3cret"), "host-1", HostConfig::default());
    let mut server = wait_until_live(id).await;
    update!(server {
        transport: ServerTransport::Auto
    })
    .await?;

    silent.store(true, Ordering::SeqCst);
    let started = tokio::time::Instant::now();
    while !announced(&broadcasts, id).contains(&"disconnected".to_string()) {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "the silent link was never noticed"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(fresh(id).await.shown_status(), ServerStatus::Offline);
    Ok(())
}
