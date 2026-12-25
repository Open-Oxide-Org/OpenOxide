//! Realtime on the panel's one port: where events are published, the `/app` WebSocket relay, the
//! size of deployment log events, and channel auth during an update hold.

use std::sync::Mutex;

use app::jobs::deploy_log::DeployLog;
use app::models::{Deployment, DeploymentStatus, Project, Server, Service, User};
use app::services::update::Store;
use futures_util::{SinkExt, StreamExt};
use laravel::config::broadcasting::ConnectionConfig;
use laravel::context::Context;
use laravel::model::create;
use laravel::testing::prelude::*;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{accept_async, connect_async};

fn reverb_app(envs: &[(&str, &str)]) -> Application {
    app::testing::configure()
        .with_envs([
            ("BROADCAST_CONNECTION", "reverb"),
            ("REVERB_APP_ID", "test-app"),
            ("REVERB_APP_KEY", "test-key"),
            ("REVERB_APP_SECRET", "test-secret"),
            ("REVERB_HOST", "panel.example.com"),
        ])
        .with_envs(envs.iter().copied())
        .create()
}

fn public_host_app() -> Application {
    reverb_app(&[("REVERB_SERVER_PORT", "9123"), ("REVERB_INTERNAL_URL", "")])
}

fn internal_url_app() -> Application {
    reverb_app(&[("REVERB_INTERNAL_URL", "http://reverb.internal:8081")])
}

fn publish_endpoint() -> String {
    match laravel::config().broadcasting.connections.get("reverb") {
        Some(ConnectionConfig::Reverb(reverb)) => reverb.endpoint.clone(),
        _ => panic!("no reverb connection"),
    }
}

#[laravel::test(app = public_host_app)]
async fn events_are_published_over_loopback_not_to_the_public_host(_app: Application) {
    assert_eq!(publish_endpoint(), "http://127.0.0.1:9123");
    assert!(laravel::config().reverb.max_request_size >= 1024 * 1024);
}

#[laravel::test(app = internal_url_app)]
async fn an_explicit_internal_url_wins(_app: Application) {
    assert_eq!(publish_endpoint(), "http://reverb.internal:8081");
}

/// Serves the whole application on a real socket, which a WebSocket upgrade needs.
async fn serve_panel(app: &Application) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let router = app.clone().into_router();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(async move { axum::serve(listener, router).await }));
    address
}

static STUB: Mutex<Option<std::net::TcpListener>> = Mutex::new(None);

/// An app whose Reverb is a socket the test answers itself.
fn stub_reverb_app() -> Application {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    *STUB.lock().unwrap() = Some(listener);
    reverb_app(&[("REVERB_INTERNAL_URL", url.as_str())])
}

#[laravel::test(app = stub_reverb_app)]
async fn the_app_socket_relays_both_ways_and_says_goodbye_when_reverb_drops(app: Application) {
    let upstream = TcpListener::from_std(STUB.lock().unwrap().take().unwrap()).unwrap();
    tokio::spawn(async move {
        let (stream, _) = upstream.accept().await.unwrap();
        let mut socket = accept_async(stream).await.unwrap();
        let message = socket.next().await.unwrap().unwrap();
        socket.send(message).await.unwrap();
        // Dropped without a Close frame, as a killed Reverb would.
    });
    let panel = serve_panel(&app).await;
    let (mut browser, _) = connect_async(format!("ws://{panel}/app/test-key")).await.unwrap();
    browser.send(Message::text("hello")).await.unwrap();

    assert_eq!(browser.next().await.unwrap().unwrap(), Message::text("hello"));
    match browser.next().await.unwrap().unwrap() {
        Message::Close(Some(frame)) => assert_eq!(frame.code, CloseCode::Away),
        other => panic!("expected a Close frame, got {other:?}"),
    }
}

fn reverb_down_app() -> Application {
    reverb_app(&[("REVERB_INTERNAL_URL", "http://127.0.0.1:1")])
}

#[laravel::test(app = reverb_down_app)]
async fn an_unreachable_reverb_is_a_502_not_an_upgrade(app: Application) {
    let panel = serve_panel(&app).await;
    match connect_async(format!("ws://{panel}/app/test-key")).await {
        Err(Error::Http(response)) => assert_eq!(response.status(), 502),
        other => panic!("expected a 502, got {other:?}"),
    }
}

#[laravel::test]
async fn a_large_log_is_broadcast_in_small_contiguous_events(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "shop",
        slug: "shop",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
    })
    .await?;
    let deployment = create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Running,
    })
    .await?;
    let broadcasts = laravel::broadcast::fake();

    let mut log = DeployLog::new(deployment.id, Vec::new()).for_user(owner.id);
    // Three-byte characters, so a chunk boundary falls inside one.
    log.output(&"✓ é".repeat(4000));
    log.flush().await;

    let events = broadcasts.broadcast_named("deployment.log");
    assert!(events.len() > 1);
    let mut received = String::new();
    for event in events {
        assert_eq!(event.payload["offset"], received.len());
        let text = event.payload["text"].as_str().unwrap();
        assert!(text.len() <= 4096);
        received.push_str(text);
    }
    assert_eq!(received, log.contents());

    Ok(())
}

fn update_dir() -> &'static str {
    static DIR: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| tempfile::tempdir().unwrap().keep().to_string_lossy().into_owned());
    &DIR
}

fn held_app() -> Application {
    reverb_app(&[("OPENOXIDE_UPDATE_DIR", update_dir())])
}

#[laravel::test(app = held_app)]
async fn channel_auth_still_answers_during_an_update_hold(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let channel = format!("private-user.{}", user.id);
    Store::new(update_dir().to_string()).hold("run")?;

    app.post("/broadcasting/auth")
        .acting_as(&user)
        .form([("channel_name", channel.as_str()), ("socket_id", "1234.5678")])
        .await
        .assert_ok();
    app.post("/projects")
        .acting_as(&user)
        .form([("name", "held")])
        .await
        .assert_status(503);

    Ok(())
}
