//! Join-token enrollment: a host with no SSH access exchanges a one-time token for its identity.

mod support;

use std::path::Path;

use app::models::{AgentJoinToken, Server, User};
use app::services::agent::{self, identity, releases};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::{Dates, Timestamp, ToSpan};
use serde_json::json;
use support::serve_panel;

fn enrolling_app() -> laravel::testing::prelude::Application {
    app::testing::configure()
        .with_envs([
            ("OPENOXIDE_IROH_BIND", "0.0.0.0:7443"),
            ("OPENOXIDE_IROH_PUBLIC", "panel.example.com:7443"),
        ])
        .create()
}

async fn setup(email: &str) -> laravel::Result<(User, Server)> {
    releases::publish_release("9.9.5", "x86_64", b"enrollable host".to_vec()).await?;
    let user = create!(User {
        name: "Enrolling Owner",
        email: email,
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "no-ssh",
        host: "192.0.2.30",
    })
    .await?;
    Ok((user, server))
}

async fn issue(app: &Application, user: &User, server: &Server) -> String {
    let response = app
        .post(format!("/servers/{}/agent/join-token", server.id))
        .acting_as(user)
        .await;
    response.assert_ok();
    response.json()["token"].as_str().unwrap().to_string()
}

/// The public key a host sends; the private half stays with it.
fn host_id() -> String {
    support::host_key(1).public().to_string()
}

fn request(token: &str) -> serde_json::Value {
    json!({ "token": token, "arch": "x86_64", "endpoint_id": host_id() })
}

fn field(bundle: &str, name: &str) -> String {
    bundle
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}=")))
        .unwrap_or_else(|| panic!("no {name} in the bundle"))
        .to_string()
}

#[laravel::test(app = enrolling_app)]
async fn a_join_token_is_exchanged_once_for_a_server_identity(app: Application) -> laravel::Result<()> {
    let (user, server) = setup("valid@example.com").await?;
    let token = issue(&app, &user, &server).await;
    let stored = AgentJoinToken::query().get().await?;
    assert_eq!(stored.len(), 1);
    assert_ne!(stored[0].token_hash, token, "only the hash is kept");
    assert_eq!(stored[0].token_hash, releases::hex_digest(token.as_bytes()));

    let response = app.post("/api/v1/agent/enroll").json(request(&token)).await;
    response.assert_ok();
    let bundle = response.text();

    let agent_token = field(&bundle, "AGENT_TOKEN");
    let enrolled = agent::authenticate_token(&agent_token).await.expect("a working token");
    assert_eq!(enrolled.id, server.id);
    use base64::Engine;
    let decode = |name: &str| {
        String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(field(&bundle, name))
                .unwrap(),
        )
        .unwrap()
    };
    let env = decode("ENV");
    assert!(env.contains(&format!("OPENOXIDE_TOKEN={agent_token}\n")));
    assert!(env.contains("OPENOXIDE_PANEL_ADDRS=panel.example.com:7443\n"));
    let panel_id = identity::endpoint_id().unwrap().to_string();
    assert!(env.contains(&format!("OPENOXIDE_PANEL_ID={panel_id}\n")));
    assert!(!bundle.contains("PRIVATE KEY"));
    let paired = Server::query().find_or_fail(server.id).await?.agent_endpoint_id;
    assert_eq!(paired, Some(host_id()));

    app.post("/api/v1/agent/enroll")
        .json(request(&token))
        .await
        .assert_unauthorized();
    assert_eq!(
        agent::authenticate_token(&agent_token).await.map(|s| s.id),
        Some(server.id),
        "a replay changes nothing"
    );

    app.get("/api/v1/agent/binary?arch=x86_64").await.assert_unauthorized();
    app.get("/api/v1/agent/binary?arch=x86_64")
        .header("Authorization", format!("Bearer {agent_token}"))
        .await
        .assert_ok();
    Ok(())
}

#[laravel::test(app = enrolling_app)]
async fn expired_revoked_and_replaced_tokens_are_refused(app: Application) -> laravel::Result<()> {
    let (user, server) = setup("refused@example.com").await?;

    let expired = issue(&app, &user, &server).await;
    let past: Timestamp = laravel::now().minus(1.minute()).into();
    update!(AgentJoinToken::query().filter(AgentJoinToken::server_id.eq(server.id)) {
        expires_at: past,
    })
    .await?;
    app.post("/api/v1/agent/enroll")
        .json(request(&expired))
        .await
        .assert_unauthorized();

    let revoked = issue(&app, &user, &server).await;
    app.delete(format!("/servers/{}/agent/join-token", server.id))
        .acting_as(&user)
        .await
        .assert_ok();
    app.post("/api/v1/agent/enroll")
        .json(request(&revoked))
        .await
        .assert_unauthorized();

    let replaced = issue(&app, &user, &server).await;
    let current = issue(&app, &user, &server).await;
    app.post("/api/v1/agent/enroll")
        .json(request(&replaced))
        .await
        .assert_unauthorized();
    app.post("/api/v1/agent/enroll")
        .json(request(&current))
        .await
        .assert_ok();
    assert!(Server::query().find_or_fail(server.id).await?.agent_token.is_some());
    Ok(())
}

#[laravel::test(app = enrolling_app)]
async fn only_the_owner_issues_join_tokens(app: Application) -> laravel::Result<()> {
    let (_, server) = setup("mine@example.com").await?;
    let stranger = User::factory().create().await?;

    app.post(format!("/servers/{}/agent/join-token", server.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();
    assert!(AgentJoinToken::query().get().await?.is_empty());
    Ok(())
}

/// The real script against the real endpoints, staged under `DESTDIR` so systemd is left alone.
#[laravel::test(app = enrolling_app)]
async fn install_sh_enrolls_without_ssh(app: Application) -> laravel::Result<()> {
    if std::env::consts::ARCH != "x86_64" {
        return Ok(());
    }
    let (user, server) = setup("installer@example.com").await?;
    // Stands in for the host binary, which the installer asks for its identity.
    let host = format!("#!/bin/sh\necho {}\n", host_id());
    releases::publish_release("9.9.6", "x86_64", host.into_bytes()).await?;
    let token = issue(&app, &user, &server).await;
    let panel = format!("http://{}", serve_panel(&app).await);
    let root = tempfile::tempdir()?;

    let installed = tokio::process::Command::new("bash")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
        .args(["--agent", &panel])
        .env("OPENOXIDE_JOIN_TOKEN", &token)
        .env("DESTDIR", root.path())
        .output()
        .await?;

    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );
    let env = std::fs::read_to_string(root.path().join("etc/openoxide/agent.env"))?;
    assert!(env.contains(&format!("OPENOXIDE_TOKEN={}.", server.id)));
    assert!(!root.path().join("etc/openoxide/certs").exists());
    let paired = Server::query().find_or_fail(server.id).await?.agent_endpoint_id;
    assert_eq!(paired, Some(host_id()));
    assert!(root.path().join("etc/systemd/system/openoxide-host.service").is_file());
    let binary = std::fs::read(root.path().join("usr/local/bin/openoxide-host"))?;
    let latest = releases::latest_for("x86_64").await?.unwrap();
    assert_eq!(releases::hex_digest(&binary), latest.sha256);
    Ok(())
}
