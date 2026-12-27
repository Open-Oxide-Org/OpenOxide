//! The panel talks gRPC to a real in-process `host_runner` that dialed out through the tunnel
//! listener, exactly as a host behind NAT would; SSH is the fallback once that link is gone.

mod support;

use std::time::Duration;

use agent_grpc::client::Client;
use agent_grpc::v1::AgentInfoRequest;

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerTransport, User};
use app::services::agent::AgentRegistry;
use app::services::agent::commands::CommandKind;
use app::services::agent::grpc;
use app::services::server::executor::{Route, ServerExecutor, route};
use host_runner::service::HostConfig;
use host_runner::tunnel::{PanelEndpoint, TunnelConfig};
use laravel::context::Context;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{
    eventually, issued_identity, serve_panel, spawn_host, spawn_host_with, spawn_tunnel, tunnel_listener,
    wait_until_live, ws_tunnel_app,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

async fn command_status(id: u64) -> AgentCommand {
    AgentCommand::query().find_or_fail(id).await.unwrap()
}

#[laravel::test]
async fn tunneled_host_runner_serves_the_mailbox_and_ssh_takes_over_when_it_drops(
    _app: Application,
) -> laravel::Result<()> {
    let user = create!(User {
        name: "Grpc Owner",
        email: "grpc-owner@example.com",
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "vagrant",
        host: "192.168.56.10",
        agent_token: Some("s3cret"),
    })
    .await?;
    update!(server {
        transport: ServerTransport::Auto
    })
    .await?;

    let panel_addr = tunnel_listener().await;
    let power_off = spawn_host(
        panel_addr,
        format!("{}.s3cret", server.id),
        "vagrant-1",
        HostConfig::default(),
    );

    let sid = server.id;
    wait_until_live(sid).await;
    let server = Server::query().find_or_fail(sid).await?;
    assert_eq!(server.agent_instance_id.as_deref(), Some("vagrant-1"));
    assert_eq!(
        route(&server),
        Ok(Route::Grpc),
        "a live host_runner carries deployments"
    );

    // `exec` rows (what `ServerExecutor` queues when this process holds no link) run over ExecTask.
    let payload = serde_json::to_string(&CommandKind::Exec {
        program: "test".into(),
        args: vec!["-d".into(), "/tmp".into()],
        stdin: None,
    })?;
    let exec = create!(AgentCommand {
        server_id: sid,
        kind: "exec",
        payload: payload.as_str(),
    })
    .await?;
    let id = exec.id;
    eventually("exec command finished", || async move {
        command_status(id).await.status.is_finished()
    })
    .await;
    let done = command_status(id).await;
    assert_eq!((done.status, done.exit_code), (AgentCommandStatus::Succeeded, Some(0)));

    // A refused program is reported as a failure, not a hang.
    let denied = serde_json::to_string(&CommandKind::Exec {
        program: "rm".into(),
        args: vec!["-rf".into(), "/".into()],
        stdin: None,
    })?;
    let rm = create!(AgentCommand {
        server_id: sid,
        kind: "exec",
        payload: denied.as_str(),
    })
    .await?;
    let id = rm.id;
    eventually("denied command finished", || async move {
        command_status(id).await.status.is_finished()
    })
    .await;
    assert_eq!(command_status(id).await.status, AgentCommandStatus::Failed);

    let registry = laravel::resolve::<AgentRegistry>().await?;

    // The host disappears (VM halted, tunnel cut): the panel notices and deployments fall back to SSH.
    let _ = power_off.send(());
    eventually("session closed", || async move {
        Server::find(sid)
            .await
            .unwrap()
            .is_some_and(|s| s.agent_status == AgentStatus::Disconnected)
    })
    .await;
    let server = Server::query().find_or_fail(sid).await?;
    assert_eq!(route(&server), Ok(Route::Ssh), "SSH is the default fallback");
    assert!(ServerExecutor::new(&server).unwrap().route() == Route::Ssh);
    assert!(!registry.is_connected(sid));

    // A pinned `agent` transport refuses to silently use SSH.
    let mut pinned = server.clone();
    update!(pinned {
        transport: ServerTransport::Agent
    })
    .await?;
    assert!(route(&pinned).is_err());
    Ok(())
}

#[laravel::test]
async fn wrong_tunnel_tokens_are_turned_away(_app: Application) -> laravel::Result<()> {
    use agent_grpc::client::read_hello;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(grpc::serve_tunnels(listener)));
    let _ = read_hello::<tokio::net::TcpStream>; // keep the client helper linked for this module's imports

    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(agent_grpc::tunnel_hello("evil", "999.guess").as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert_eq!(answer, "ERR unauthorized\n");
    Ok(())
}

#[laravel::test]
async fn server_executor_uses_the_live_link_for_exec_upload_and_shell(_app: Application) -> laravel::Result<()> {
    let user = create!(User {
        name: "Executor Owner",
        email: "executor-owner@example.com",
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "executor-node",
        host: "192.168.56.11",
        agent_token: Some("s3cret"),
    })
    .await?;

    let uploads = tempfile::tempdir().unwrap();
    let panel_addr = tunnel_listener().await;
    let _power = spawn_host(
        panel_addr,
        format!("{}.s3cret", server.id),
        "executor-1",
        HostConfig {
            allow_shell: true,
            upload_roots: vec![uploads.path().canonicalize().unwrap()],
            ..Default::default()
        },
    );
    let server = wait_until_live(server.id).await;

    let executor = ServerExecutor::new(&server).unwrap();
    assert_eq!(executor.route(), Route::Grpc);

    // exec: direct ExecTask through the in-process client, with real exit codes.
    let ok = executor
        .exec("test", &["-d", "/"], b"", Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(ok.code, 0);
    let missing = executor
        .exec("test", &["-d", "/definitely/not/here"], b"", Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(missing.code, 1);
    let denied = executor
        .exec("sh", &["-c", "id"], b"", Duration::from_secs(10))
        .await
        .unwrap_err();
    assert!(denied.contains("not allow-listed"), "{denied}");

    // upload: UploadFile writes inside the host's upload roots only.
    let target = uploads.path().canonicalize().unwrap().join("nested/hello.txt");
    executor
        .upload(target.to_str().unwrap(), b"hello host".to_vec())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"hello host");
    let escaped = executor
        .upload("/etc/openoxide-escape", b"x".to_vec())
        .await
        .unwrap_err();
    assert!(escaped.contains("outside the upload roots"), "{escaped}");

    // shell: input, output, resize and the exit code travel over the bidirectional stream.
    let shell = executor.shell(80, 24, Some("sh")).await.unwrap();
    assert_eq!(shell.transport(), "grpc");
    shell.write(b"echo grpc-shell-$((20+22))\n").await.unwrap();
    let mut seen = String::new();
    while !seen.contains("grpc-shell-42") {
        let chunk = tokio::time::timeout(Duration::from_secs(10), shell.read_next())
            .await
            .expect("shell output")
            .expect("shell still open");
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    shell.resize(120, 40).await.unwrap();
    shell.write(b"exit 3\n").await.unwrap();
    while tokio::time::timeout(Duration::from_secs(10), shell.read_next())
        .await
        .expect("shell closes")
        .is_some()
    {}
    eventually("exit code recorded", || async { shell.exit_code() == Some(3) }).await;
    Ok(())
}

#[laravel::test]
async fn a_host_without_shell_access_falls_back_to_ssh_unless_pinned_to_the_agent(
    _app: Application,
) -> laravel::Result<()> {
    let user = create!(User {
        name: "Fallback Owner",
        email: "fallback-owner@example.com",
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "locked-down",
        host: "192.168.56.12",
        agent_token: Some("s3cret"),
    })
    .await?;

    let panel_addr = tunnel_listener().await;
    let _power = spawn_host(
        panel_addr,
        format!("{}.s3cret", server.id),
        "locked-1",
        HostConfig::default(),
    );
    let mut server = wait_until_live(server.id).await;

    // Shell disabled on the host and no SSH key attached: the SSH fallback is attempted and says why it cannot run.
    let error = ServerExecutor::new(&server)
        .unwrap()
        .shell(80, 24, None)
        .await
        .err()
        .unwrap();
    assert!(error.contains("no SSH key attached for fallback"), "{error}");

    update!(server {
        transport: ServerTransport::Agent
    })
    .await?;
    let error = ServerExecutor::new(&server)
        .unwrap()
        .shell(80, 24, None)
        .await
        .err()
        .unwrap();
    assert!(error.contains("shell capability is disabled"), "{error}");
    Ok(())
}

/// A connected host, its owner, and a client clone that outlives the registry entry.
async fn linked_server(name: &str) -> laravel::Result<(User, Server, Client, oneshot::Sender<()>)> {
    let user = User::factory().create().await?;
    let server = create!(Server {
        user_id: user.id,
        name: name,
        host: "192.168.56.20",
        agent_token: Some("s3cret"),
    })
    .await?;
    let panel_addr = tunnel_listener().await;
    let power = spawn_host(panel_addr, format!("{}.s3cret", server.id), name, HostConfig::default());
    let server = wait_until_live(server.id).await;
    let registry = laravel::resolve::<AgentRegistry>().await?;
    let client = registry.grpc_client(server.id).expect("a live link");
    Ok((user, server, client, power))
}

async fn is_closed(client: &Client) -> bool {
    let mut client = client.clone();
    let call = client.get_agent_info(AgentInfoRequest::default());
    matches!(tokio::time::timeout(Duration::from_secs(2), call).await, Ok(Err(_)))
}

#[laravel::test]
async fn removing_the_agent_cuts_its_live_link(app: Application) -> laravel::Result<()> {
    let (user, server, client, _power) = linked_server("removed-agent").await?;
    assert!(!is_closed(&client).await);

    app.delete(format!("/servers/{}/agent", server.id))
        .acting_as(&user)
        .await
        .assert_redirect_to("/servers");

    assert!(is_closed(&client).await);
    let id = server.id;
    eventually("agent marked disconnected", || async move {
        Server::query().find_or_fail(id).await.unwrap().agent_status == AgentStatus::Disconnected
    })
    .await;
    Ok(())
}

#[laravel::test]
async fn deleting_the_server_cuts_its_live_link(app: Application) -> laravel::Result<()> {
    let (user, server, client, _power) = linked_server("deleted-server").await?;

    app.delete(format!("/servers/{}", server.id))
        .acting_as(&user)
        .await
        .assert_redirect_to("/servers");

    assert!(Server::find(server.id).await?.is_none());
    assert!(is_closed(&client).await);
    Ok(())
}

#[laravel::test]
async fn a_token_rotated_by_another_process_cuts_the_live_link(_app: Application) -> laravel::Result<()> {
    let (_user, mut server, client, _power) = linked_server("rotated-token").await?;

    update!(server {
        agent_token: Some("rotated")
    })
    .await?;

    let client = &client;
    eventually("old link closed", || async move { is_closed(client).await }).await;
    Ok(())
}

#[laravel::test]
async fn silent_connections_beyond_the_handshake_limit_wait_their_turn(_app: Application) -> laravel::Result<()> {
    let address = tunnel_listener().await;
    let mut silent = Vec::new();
    for _ in 0..grpc::MAX_PENDING_HANDSHAKES {
        silent.push(TcpStream::connect(&address).await?);
    }

    let mut waiting = TcpStream::connect(&address).await?;
    waiting
        .write_all(agent_grpc::tunnel_hello("late", "999.guess").as_bytes())
        .await?;
    let mut answer = String::new();
    let early = tokio::time::timeout(Duration::from_millis(500), waiting.read_to_string(&mut answer)).await;
    assert!(early.is_err(), "handled past the limit: {answer}");

    silent.pop();
    tokio::time::timeout(Duration::from_secs(5), waiting.read_to_string(&mut answer))
        .await
        .expect("a freed slot was not reused")?;
    assert_eq!(answer, "ERR unauthorized\n");
    Ok(())
}

async fn ws_server(name: &str) -> laravel::Result<Server> {
    let user = User::factory().create().await?;
    create!(Server {
        user_id: user.id,
        name: name,
        host: "192.168.56.30",
        agent_token: Some("s3cret"),
    })
    .await
}

#[laravel::test(app = ws_tunnel_app)]
async fn rpcs_and_heartbeats_run_over_a_websocket_link_and_revocation_cuts_it(app: Application) -> laravel::Result<()> {
    let server = ws_server("ws-rpc").await?;
    let uploads = tempfile::tempdir().unwrap();
    let panel = serve_panel(&app).await;
    let _power = spawn_host_with(
        format!("ws://{panel}/agent-tunnel"),
        format!("{}.s3cret", server.id),
        "ws-rpc-1",
        HostConfig {
            upload_roots: vec![uploads.path().canonicalize().unwrap()],
            ..Default::default()
        },
        Some(issued_identity(&server)),
    );
    let mut server = wait_until_live(server.id).await;

    let executor = ServerExecutor::new(&server).unwrap();
    assert_eq!(executor.route(), Route::Grpc);
    let ok = executor
        .exec("test", &["-d", "/"], b"", Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(ok.code, 0);
    // Larger than one HTTP/2 window and many WebSocket messages.
    let payload = vec![b'x'; 2 * 1024 * 1024];
    let target = uploads.path().canonicalize().unwrap().join("large.bin");
    executor
        .upload(target.to_str().unwrap(), payload.clone())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), payload);

    let registry = laravel::resolve::<AgentRegistry>().await?;
    let client = registry.grpc_client(server.id).expect("a live link");
    let beat = tokio_stream::once(agent_grpc::v1::HeartbeatRequest { seq: 7 });
    let mut replies = client.clone().heartbeat(beat).await.unwrap().into_inner();
    assert_eq!(replies.message().await.unwrap().unwrap().seq, 7);

    update!(server {
        agent_token: Some("rotated")
    })
    .await?;
    let client = &client;
    eventually("WebSocket link closed", || async move { is_closed(client).await }).await;
    Ok(())
}

#[laravel::test(app = ws_tunnel_app)]
async fn a_host_that_cannot_reach_the_tunnel_port_falls_back_to_the_web_port(app: Application) -> laravel::Result<()> {
    let server = ws_server("ws-fallback").await?;
    let panel = serve_panel(&app).await;
    // A port nothing listens on, as a firewall that rejects 7443 looks.
    let closed = TcpListener::bind("127.0.0.1:0").await?.local_addr()?;
    let _power = spawn_tunnel(TunnelConfig {
        endpoint: PanelEndpoint::Tcp(closed.to_string()),
        fallbacks: vec![format!("ws://{panel}/agent-tunnel").parse().unwrap()],
        token: format!("{}.s3cret", server.id),
        instance_id: "ws-fallback-1".into(),
        tls: true,
        mtls: Some(issued_identity(&server)),
    });

    let live = wait_until_live(server.id).await;
    assert_eq!(live.agent_instance_id.as_deref(), Some("ws-fallback-1"));
    Ok(())
}

#[laravel::test(app = ws_tunnel_app)]
async fn unauthenticated_websockets_past_the_handshake_limit_are_turned_away(app: Application) -> laravel::Result<()> {
    use tokio_tungstenite::connect_async;
    let panel = serve_panel(&app).await;
    let url = format!("ws://{panel}/agent-tunnel");
    let mut silent = Vec::new();
    for _ in 0..grpc::MAX_PENDING_HANDSHAKES {
        silent.push(connect_async(&url).await.expect("within the limit").0);
    }
    match connect_async(&url).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => assert_eq!(response.status(), 503),
        other => panic!("expected a 503, got {other:?}"),
    }

    drop(silent);
    let url = &url;
    eventually("slots freed", || async move { connect_async(url).await.is_ok() }).await;
    Ok(())
}
