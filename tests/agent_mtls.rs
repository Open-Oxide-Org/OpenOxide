//! The panel's tunnel listener demands CA-signed client certificates on top of the bearer token, and
//! the certificate must name the same server the token does.

mod support;

use std::time::Duration;

use agent_grpc::tls::TunnelAcceptor;
use app::models::{Server, User};
use app::services::agent::mtls;
use host_runner::service::HostConfig;
use host_runner::tunnel::TunnelMtls;
use laravel::model::create;
use laravel::testing::prelude::*;
use platform::utils::mtls::{generate_ca, sign_agent_leaf, sign_panel_identity};
use support::{issued_identity, mtls_tunnel_listener, serve_panel, spawn_host_with, wait_until_live, ws_tunnel_app};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

async fn server(name: &str) -> laravel::Result<Server> {
    let user = create!(User {
        name: name,
        email: format!("{name}@example.com").as_str(),
        password: "password123",
    })
    .await?;
    create!(Server {
        user_id: user.id,
        name: name,
        host: "127.0.0.1",
        agent_token: Some("s3cret"),
    })
    .await
}

struct Ca {
    cert: String,
    key: String,
}

fn acceptor(ca: &Ca) -> TunnelAcceptor {
    let panel = sign_panel_identity(&ca.cert, &ca.key, &["127.0.0.1".into()]).unwrap();
    TunnelAcceptor::new(&ca.cert, &panel.cert, &panel.key).unwrap()
}

fn host_identity(ca: &Ca, server_id: i64) -> TunnelMtls {
    let leaf = sign_agent_leaf(&ca.cert, &ca.key, server_id, &[]).unwrap();
    TunnelMtls {
        ca_pem: ca.cert.clone(),
        identity: Some((leaf.cert, leaf.key)),
        server_name: None,
    }
}

fn ca() -> Ca {
    let ca = generate_ca().unwrap();
    Ca {
        cert: ca.cert_pem,
        key: ca.key_pem,
    }
}

#[laravel::test]
async fn a_host_with_a_ca_signed_certificate_for_its_own_server_connects(_app: Application) -> laravel::Result<()> {
    let server = server("mtls-ok").await?;
    let ca = ca();
    let panel_addr = mtls_tunnel_listener(acceptor(&ca)).await;
    let _host = spawn_host_with(
        panel_addr,
        format!("{}.s3cret", server.id),
        "mtls-1",
        HostConfig::default(),
        Some(host_identity(&ca, server.id as i64)),
    );

    let live = wait_until_live(server.id).await;
    assert_eq!(live.agent_instance_id.as_deref(), Some("mtls-1"));
    Ok(())
}

#[laravel::test]
async fn a_valid_token_with_another_servers_certificate_is_refused(_app: Application) -> laravel::Result<()> {
    let server = server("mtls-mismatch").await?;
    let ca = ca();
    let panel_addr = mtls_tunnel_listener(acceptor(&ca)).await;
    let _host = spawn_host_with(
        panel_addr,
        format!("{}.s3cret", server.id),
        "mtls-2",
        HostConfig::default(),
        Some(host_identity(&ca, server.id as i64 + 1000)),
    );

    tokio::time::sleep(Duration::from_secs(2)).await;
    let current = Server::query().find_or_fail(server.id).await?;
    assert!(
        !app::services::agent::grpc::is_grpc_live(&current),
        "certificate names another server"
    );
    Ok(())
}

#[test]
fn provisioned_hosts_require_client_certificates_and_dial_with_them() {
    let env = mtls::host_env();
    for line in [
        "OPENOXIDE_TLS_CERT=/etc/openoxide/certs/agent.crt",
        "OPENOXIDE_TLS_KEY=/etc/openoxide/certs/agent.key",
        "OPENOXIDE_TLS_CLIENT_CA=/etc/openoxide/certs/ca.crt",
        "OPENOXIDE_TUNNEL_TLS=1",
        "OPENOXIDE_TUNNEL_CA=/etc/openoxide/certs/ca.crt",
        "OPENOXIDE_TUNNEL_CLIENT_CERT=/etc/openoxide/certs/agent.crt",
        "OPENOXIDE_TUNNEL_CLIENT_KEY=/etc/openoxide/certs/agent.key",
    ] {
        assert!(env.lines().any(|l| l == line), "missing {line}");
    }
    assert!(mtls::peer_matches(7, &["openoxide-agent-7".into()]));
    assert!(!mtls::peer_matches(7, &["openoxide-agent-8".into(), "other".into()]));
    assert!(!mtls::peer_matches(7, &[]));
}

/// The route's answer to a plain upgrade: 101, or the status it refused with.
async fn upgrade_status(panel: &str, origin: Option<&str>) -> u16 {
    let mut request = format!("ws://{panel}/agent-tunnel").into_client_request().unwrap();
    if let Some(origin) = origin {
        request.headers_mut().insert("origin", origin.parse().unwrap());
    }
    match connect_async(request).await {
        Ok((_, response)) => response.status().as_u16(),
        Err(Error::Http(response)) => response.status().as_u16(),
        Err(error) => panic!("no answer: {error}"),
    }
}

async fn stays_offline(server: &Server) -> laravel::Result<bool> {
    tokio::time::sleep(Duration::from_secs(2)).await;
    let current = Server::query().find_or_fail(server.id).await?;
    Ok(!app::services::agent::grpc::is_grpc_live(&current))
}

#[laravel::test(app = ws_tunnel_app)]
async fn a_host_connects_over_a_websocket_with_mtls_inside(app: Application) -> laravel::Result<()> {
    let server = server("ws-mtls").await?;
    let panel = serve_panel(&app).await;
    let _host = spawn_host_with(
        format!("ws://{panel}/agent-tunnel"),
        format!("{}.s3cret", server.id),
        "ws-1",
        HostConfig::default(),
        Some(issued_identity(&server)),
    );

    let live = wait_until_live(server.id).await;
    assert_eq!(live.agent_instance_id.as_deref(), Some("ws-1"));
    Ok(())
}

#[laravel::test(app = ws_tunnel_app)]
async fn wrong_client_certificates_are_refused_over_a_websocket(app: Application) -> laravel::Result<()> {
    let server = server("ws-wrong-cert").await?;
    let mut other = server.clone();
    other.id += 1000;
    let panel = serve_panel(&app).await;
    let endpoint = format!("ws://{panel}/agent-tunnel");
    let token = format!("{}.s3cret", server.id);

    // Signed by the panel, but for another server.
    let _another = spawn_host_with(
        endpoint.clone(),
        token.clone(),
        "ws-other-server",
        HostConfig::default(),
        Some(issued_identity(&other)),
    );
    // Signed by a CA the panel never heard of, while still trusting the panel's own.
    let stranger = host_identity(&ca(), server.id as i64);
    let _stranger = spawn_host_with(
        endpoint,
        token,
        "ws-stranger",
        HostConfig::default(),
        Some(TunnelMtls {
            identity: stranger.identity,
            ..issued_identity(&server)
        }),
    );

    assert!(stays_offline(&server).await?);
    Ok(())
}

#[laravel::test(app = ws_tunnel_app)]
async fn a_request_with_a_browser_origin_is_refused(app: Application) {
    let panel = serve_panel(&app).await;
    assert_eq!(upgrade_status(&panel, None).await, 101);
    assert_eq!(upgrade_status(&panel, Some("https://panel.example.com")).await, 403);
    assert_eq!(upgrade_status(&panel, Some("null")).await, 403);
}

fn ws_without_mtls_app() -> Application {
    app::testing::configure()
        .with_envs([("OPENOXIDE_TUNNEL_WS", "on"), ("OPENOXIDE_AGENT_MTLS", "false")])
        .create()
}

#[laravel::test(app = ws_without_mtls_app)]
async fn there_is_no_websocket_route_without_mtls(app: Application) {
    let panel = serve_panel(&app).await;
    assert_eq!(upgrade_status(&panel, None).await, 404);
}

#[laravel::test]
async fn the_websocket_route_is_off_unless_switched_on(app: Application) {
    let panel = serve_panel(&app).await;
    assert_eq!(upgrade_status(&panel, None).await, 404);
}
