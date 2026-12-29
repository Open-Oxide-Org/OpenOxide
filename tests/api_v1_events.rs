//! `GET /api/v1/events` against a real Reverb: who may connect, what reaches the socket, and that
//! one workspace never hears of another.

#[path = "support/api_token.rs"]
mod api_token;
#[path = "support/mcp.rs"]
mod support;

use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use api_token::bearer;
use app::events::ServerMetricsUpdated;
use app::models::{ApiToken, DeploymentStatus, InAppNotification, NotificationLevel, TokenScope, User, Workspace};
use futures_util::StreamExt;
use laravel::context::Context;
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{Stack, deployment, stack, user};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

const WAIT: Duration = Duration::from_secs(10);

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn reverb_app() -> Application {
    let port = free_port().to_string();
    let url = format!("http://127.0.0.1:{port}");
    app::testing::configure()
        .with_envs([
            ("BROADCAST_CONNECTION", "reverb"),
            ("REVERB_APP_ID", "test-app"),
            ("REVERB_APP_KEY", "test-key"),
            ("REVERB_APP_SECRET", "test-secret"),
            ("REVERB_SERVER_HOST", "127.0.0.1"),
            ("REVERB_SERVER_PORT", port.as_str()),
            ("REVERB_INTERNAL_URL", url.as_str()),
        ])
        .create()
}

/// The `reverb:start` process, which the framework only runs from the application's binary.
struct Reverb(Child);

impl Reverb {
    async fn start() -> Self {
        let port = laravel::config().reverb.port.to_string();
        let child = Command::new(env!("CARGO_BIN_EXE_openoxide-laravel"))
            .args(["reverb:start", "--host=127.0.0.1", "--port", &port])
            .envs([
                ("APP_ENV", "testing"),
                ("REVERB_APP_ID", "test-app"),
                ("REVERB_APP_KEY", "test-key"),
                ("REVERB_APP_SECRET", "test-secret"),
            ])
            .stdout(Stdio::null())
            .spawn()
            .expect("the application binary runs");
        let reverb = Self(child);
        let listening = async {
            while TcpStream::connect(format!("127.0.0.1:{port}")).await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(WAIT, listening)
            .await
            .expect("Reverb listens in time");
        reverb
    }
}

impl Drop for Reverb {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Serves the panel on a real socket, which a WebSocket upgrade needs.
async fn serve_panel(app: &Application) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let router = app.clone().into_router();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(async move { axum::serve(listener, router).await }));
    address
}

async fn connect(panel: &str, authorization: Option<&str>) -> Result<Client, Error> {
    let mut request = format!("ws://{panel}/api/v1/events").into_client_request()?;
    if let Some(authorization) = authorization {
        request
            .headers_mut()
            .insert("authorization", authorization.parse().unwrap());
    }
    Ok(connect_async(request).await?.0)
}

async fn frame(client: &mut Client) -> Value {
    loop {
        let message = tokio::time::timeout(WAIT, client.next())
            .await
            .expect("an event in time")
            .expect("an open socket")
            .expect("a readable frame");
        if let Message::Text(text) = message {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

/// Skips to the next `name` event, collecting everything on the way.
async fn until(client: &mut Client, name: &str, seen: &mut Vec<Value>) -> Value {
    loop {
        let event = frame(client).await;
        seen.push(event.clone());
        if event["event"] == name {
            return event["data"].clone();
        }
    }
}

struct Tenant {
    owner: User,
    workspace: Workspace,
    authorization: String,
    stack: Stack,
}

async fn tenant(name: &str) -> laravel::Result<Tenant> {
    let owner = user(&format!("{name}@example.com")).await?;
    let workspace = Workspace::open(&owner, name, false).await?;
    let authorization = bearer(&owner).await?;
    let stack = stack(&owner, &workspace, name).await?;

    Ok(Tenant {
        owner,
        workspace,
        authorization,
        stack,
    })
}

async fn sample(server_id: u64) -> laravel::Result<()> {
    ServerMetricsUpdated {
        server_id,
        cpu_percent: 12.5,
        mem_used: 1,
        mem_total: 2,
        disk_used: 3,
        disk_total: 4,
        load1: 0.5,
        containers_running: 2,
        net_rx: 0,
        net_tx: 0,
        recorded_at: "2026-12-28T00:00:00Z".to_string(),
    }
    .dispatch()
    .await
}

async fn notify(user: &User, workspace: &Workspace, title: &str) {
    InAppNotification::push(
        user.id,
        Some(workspace.id),
        NotificationLevel::Error,
        title,
        "body",
        None,
    )
    .await;
}

#[laravel::test(app = reverb_app)]
async fn the_stream_needs_a_bearer_token_with_the_read_scope(app: Application) -> laravel::Result<()> {
    let mine = tenant("auth").await?;
    let token = format!("oxo_{}", laravel::str::random(40));
    create!(ApiToken {
        user_id: mine.owner.id,
        workspace_id: Some(mine.workspace.id),
        name: "deploy only",
        prefix: &token[..12],
        token_hash: ApiToken::hash(&token),
        scopes: Some(Json(vec![TokenScope::Deploy])),
    })
    .await?;

    let _reverb = Reverb::start().await;
    let panel = serve_panel(&app).await;
    let unscoped = format!("Bearer {token}");
    for (authorization, status) in [(None, 401), (Some("Bearer oxo_wrong"), 401), (Some(&*unscoped), 403)] {
        match connect(&panel, authorization).await {
            Err(Error::Http(response)) => assert_eq!(response.status(), status),
            other => panic!("expected {status}, got {other:?}"),
        }
    }

    Ok(())
}

#[laravel::test(app = reverb_app)]
async fn changes_arrive_live_and_only_from_the_tokens_workspace(app: Application) -> laravel::Result<()> {
    let mine = tenant("mine").await?;
    let theirs = tenant("theirs").await?;
    // The same person elsewhere: their channel carries both workspaces, the stream only one.
    let other = Workspace::open(&mine.owner, "other", false).await?;
    let elsewhere = stack(&mine.owner, &other, "elsewhere").await?;

    let _reverb = Reverb::start().await;
    let panel = serve_panel(&app).await;
    let mut client = connect(&panel, Some(&mine.authorization)).await.unwrap();
    assert_eq!(
        frame(&mut client).await,
        json!({ "event": "ready", "data": { "workspace_id": mine.workspace.id } })
    );

    for stack in [&theirs.stack, &elsewhere] {
        deployment(&stack.service, DeploymentStatus::Running).await?;
        sample(stack.server.id).await?;
    }
    notify(&theirs.owner, &theirs.workspace, "theirs").await;
    notify(&mine.owner, &other, "elsewhere").await;

    let mut seen = Vec::new();
    let mut running = deployment(&mine.stack.service, DeploymentStatus::Queued).await?;
    let queued = until(&mut client, "deployment.status", &mut seen).await;
    assert_eq!(
        queued,
        json!({
            "deployment_id": running.id,
            "service_id": mine.stack.service.id,
            "project_id": mine.stack.project.id,
            "status": "queued",
        })
    );
    update!(running {
        status: DeploymentStatus::Failed
    })
    .await?;
    assert_eq!(
        until(&mut client, "deployment.status", &mut seen).await["status"],
        "failed"
    );

    let mut service = mine.stack.service.clone();
    update!(service { name: "renamed" }).await?;
    let status = until(&mut client, "service.status", &mut seen).await;
    assert_eq!(status["service_id"], service.id);

    sample(mine.stack.server.id).await?;
    let metrics = until(&mut client, "server.metrics", &mut seen).await;
    assert_eq!(metrics["server_id"], mine.stack.server.id);
    assert_eq!(metrics["cpu_percent"], 12.5);

    notify(&mine.owner, &mine.workspace, "Deploy failed").await;
    let pushed = until(&mut client, "notification.created", &mut seen).await;
    assert_eq!(pushed["title"], "Deploy failed");
    assert_eq!(pushed["level"], "error");

    for event in &seen {
        let data = &event["data"];
        assert!(
            data.get("server_id").is_none_or(|id| *id == mine.stack.server.id),
            "{event}"
        );
        assert!(
            data.get("service_id").is_none_or(|id| *id == mine.stack.service.id),
            "{event}"
        );
        assert!(
            data.get("workspace_id").is_none_or(|id| *id == mine.workspace.id),
            "{event}"
        );
    }
    Ok(())
}

#[laravel::test(app = reverb_app)]
async fn a_revoked_token_is_disconnected(app: Application) -> laravel::Result<()> {
    let mine = tenant("revoked").await?;

    let _reverb = Reverb::start().await;
    let panel = serve_panel(&app).await;
    let mut client = connect(&panel, Some(&mine.authorization)).await.unwrap();
    assert_eq!(frame(&mut client).await["event"], "ready");

    for token in ApiToken::query()
        .filter(ApiToken::user_id.eq(mine.owner.id))
        .get()
        .await?
    {
        token.delete().await?;
    }
    let mut owner = User::find_or_fail(mine.owner.id).await?;
    update!(owner { name: "Renamed" }).await?;

    loop {
        match tokio::time::timeout(WAIT, client.next())
            .await
            .expect("a close in time")
        {
            Some(Ok(Message::Close(Some(close)))) => {
                assert_eq!(close.code, CloseCode::Policy);
                break;
            }
            Some(Ok(_)) => {}
            other => panic!("expected a Close frame, got {other:?}"),
        }
    }

    Ok(())
}
