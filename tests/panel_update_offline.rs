//! Updating the panel and its hosts while a server is unreachable: nothing waits on it for long,
//! and it is reported as skipped or offline.

use std::time::{Duration, Instant};

use app::actions::system_update;
use app::jobs::UpdateAgent;
use app::models::{AgentStatus, Server, SshKey, User};
use app::services::agent::releases;
use app::services::update::{AgentOutcome, AgentState, Phase, Run};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

fn quick_app() -> Application {
    let dir = tempfile::tempdir().unwrap().keep().to_string_lossy().into_owned();
    app::testing::configure()
        .with_envs([
            ("OPENOXIDE_UPDATE_DIR", dir),
            ("AGENT_RECONNECT_TIMEOUT_SECS", "2".to_string()),
        ])
        .create()
}

/// A server whose SSH port nothing listens on, with an agent that stopped answering.
async fn offline_server(user: &User, name: &str, key_id: Option<u64>) -> laravel::Result<Server> {
    let closed = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    let mut server = create!(Server {
        user_id: user.id,
        name: name,
        host: "127.0.0.1",
        port: i32::from(closed),
        ssh_key_id: key_id,
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        agent_version: Some("0.0.1"),
        agent_arch: Some("x86_64"),
    })
    .await?;
    Ok(server)
}

async fn key(user: &User) -> laravel::Result<SshKey> {
    create!(SshKey {
        user_id: user.id,
        name: "deploy",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "key",
    })
    .await
}

#[laravel::test(app = quick_app)]
async fn offline_hosts_share_one_reconnect_wait_and_are_skipped(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let mut run = Run::new("v1.0.0", "v1.1.0", "admin@example.com");
    run.phase = Phase::Agents;
    for name in ["one", "two", "three"] {
        let server = offline_server(&user, name, None).await?;
        run.agents.push(AgentOutcome {
            server_id: server.id,
            name: server.name,
            state: AgentState::Pending,
            detail: None,
        });
    }
    let store = app::services::update::store();
    store.begin(&run).unwrap();

    let started = Instant::now();
    system_update::update_agents(&store, tempfile::tempdir()?.path()).await?;

    assert!(started.elapsed() < Duration::from_secs(5), "waited once per host");
    let run = store.current().unwrap();
    assert_eq!(run.phase, Phase::Completed);
    for agent in &run.agents {
        assert_eq!(agent.state, AgentState::Skipped);
        assert!(agent.detail.as_deref().unwrap().contains("offline"));
    }
    assert!(run.log.last().unwrap().message.contains("3 agent(s) were skipped"));
    Ok(())
}

#[laravel::test(app = quick_app)]
async fn updating_an_unreachable_host_is_refused_at_once(app: Application) -> laravel::Result<()> {
    let queue = laravel::queue::fake();
    let user = User::factory().create().await?;
    let keyed = offline_server(&user, "edge-1", Some(key(&user).await?.id)).await?;
    let keyless = offline_server(&user, "edge-2", None).await?;

    for server in [&keyed, &keyless] {
        app.post(format!("/servers/{}/agent/upgrades", server.id))
            .acting_as(&user)
            .json(serde_json::json!({}))
            .await
            .assert_invalid(&["agent"]);
    }

    queue.assert_nothing_pushed();
    Ok(())
}

#[laravel::test(app = quick_app)]
async fn a_queued_update_skips_a_host_that_went_away(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let server = offline_server(&user, "edge-1", Some(key(&user).await?.id)).await?;
    let release = releases::publish_release("9.9.9", "x86_64", b"\x7fELF-next".to_vec()).await?;

    app.job(UpdateAgent { server_id: server.id }).await.assert_succeeded();

    let server = Server::query().find_or_fail(server.id).await?;
    assert!(server.agent_error.unwrap().starts_with("Agent update skipped:"));
    laravel::storage::disk(&release.disk)?
        .delete(&release.storage_path)
        .await?;
    Ok(())
}
