//! The panel drives a real in-process `host_runner` that dialed it over `iroh`, exactly as a host
//! behind NAT would; SSH is the fallback once that link is gone.

mod support;

use std::time::Duration;

use agent_proto::transport::{CloseCode, HostDialer, TransportError};
use agent_proto::{AgentClient, EndpointAddr, SecretKey};

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, ServerTransport, User};
use app::services::agent::AgentRegistry;
use app::services::agent::commands::CommandKind;
use app::services::agent::link::is_relay_probe;
use app::services::server::executor::{Route, ServerExecutor, route};
use host_runner::service::{HostConfig, HostService};
use iroh::endpoint::IncomingAddr;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{Host, eventually, loopback, panel_listener, spawn_host, wait_until_live};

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

    let panel_addr = panel_listener().await;
    let power_off = spawn_host(panel_addr, server.id, "vagrant-1", HostConfig::default()).await;

    let sid = server.id;
    wait_until_live(sid).await;
    let server = Server::query().find_or_fail(sid).await?;
    assert_eq!(server.agent_instance_id.as_deref(), Some("vagrant-1"));
    assert_eq!(
        route(&server),
        Ok(Route::Agent),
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
    power_off.power_off();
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
async fn a_host_no_server_is_paired_with_is_turned_away(_app: Application) -> laravel::Result<()> {
    let panel = panel_listener().await;
    let dialer = HostDialer::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let address = EndpointAddr::new(panel.id).with_ip_addr(panel.address);
    let hello = HostService::new(Default::default(), HostConfig::default()).hello();

    let ended = match dialer.dial(address, hello).await {
        Ok(session) => session.serve_control().await,
        Err(error) => error,
    };

    assert!(
        matches!(ended, TransportError::Closed(CloseCode::Unauthorized)),
        "{ended:?}"
    );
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
    let panel_addr = panel_listener().await;
    let _power = spawn_host(
        panel_addr,
        server.id,
        "executor-1",
        HostConfig {
            allow_shell: true,
            upload_roots: vec![uploads.path().canonicalize().unwrap()],
            ..Default::default()
        },
    )
    .await;
    let server = wait_until_live(server.id).await;

    let executor = ServerExecutor::new(&server).unwrap();
    assert_eq!(executor.route(), Route::Agent);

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
    assert_eq!(shell.transport(), "agent");
    // Colour and a UTF-8 locale, as the browser terminal expects.
    shell
        .write(b"echo env-$TERM-$COLORTERM-$CLICOLOR-$(locale charmap)-done; printf 'uni-\\303\\251\\n'\n")
        .await
        .unwrap();
    let mut seen = String::new();
    while !(seen.contains("env-xterm-256color-truecolor-1-UTF-8-done") && seen.contains("uni-é")) {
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

    let panel_addr = panel_listener().await;
    let _power = spawn_host(panel_addr, server.id, "locked-1", HostConfig::default()).await;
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
async fn linked_server(name: &str) -> laravel::Result<(User, Server, AgentClient, Host)> {
    let user = User::factory().create().await?;
    let server = create!(Server {
        user_id: user.id,
        name: name,
        host: "192.168.56.20",
        agent_token: Some("s3cret"),
    })
    .await?;
    let panel_addr = panel_listener().await;
    let power = spawn_host(panel_addr, server.id, name, HostConfig::default()).await;
    let server = wait_until_live(server.id).await;
    let registry = laravel::resolve::<AgentRegistry>().await?;
    let client = registry.client(server.id).expect("a live link");
    Ok((user, server, client, power))
}

async fn is_closed(client: &AgentClient) -> bool {
    let call = client.get_server_metrics();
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

#[test]
fn only_a_relay_probe_reply_is_kept_out_of_the_warnings() {
    let from = |address: &str| IncomingAddr::Ip(address.parse().unwrap());

    assert!(is_relay_probe(&from("5.223.65.62:7842")));
    assert!(!is_relay_probe(&from("5.223.65.62:17443")));
    assert!(!is_relay_probe(&from("127.0.0.1:38926")));
}
