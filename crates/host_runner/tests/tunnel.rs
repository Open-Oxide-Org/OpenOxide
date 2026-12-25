//! Dial-out tunnel: the host connects to the "panel", which then drives it as a gRPC client.
mod common;
use agent_grpc::client::{Client, read_hello};
use agent_grpc::tls::TunnelAcceptor;
use agent_grpc::v1::*;
use agent_grpc::ws::{Payload, WsFrames, WsIo};
use common::*;
use host_runner::service::{HostConfig, HostService};
use host_runner::tunnel::{self, Backoff, PanelEndpoint, TunnelConfig, TunnelMtls};
use platform::utils::mtls::{generate_ca, sign_agent_leaf, sign_panel_identity};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::{Bytes, Message};

async fn start_service() -> (Arc<HostService>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = HostConfig {
        instance_id: "vagrant-1".into(),
        upload_roots: vec![dir.path().to_path_buf()],
        ..Default::default()
    };
    (Arc::new(HostService::new(policy(dir.path()), config)), dir)
}

async fn accept_tunnel(listener: &TcpListener, expect_token: &str) -> Client {
    let (stream, _) = listener.accept().await.unwrap();
    let hello = read_hello(stream).await.unwrap();
    assert_eq!(hello.instance_id, "vagrant-1");
    assert_eq!(hello.token, expect_token);
    hello.accept().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn host_dials_out_and_the_panel_drives_every_rpc_over_that_link() {
    let (svc, dir) = start_service().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = TunnelConfig {
        endpoint: PanelEndpoint::Tcp(listener.local_addr().unwrap().to_string()),
        fallbacks: Vec::new(),
        token: "7.s3cret".into(),
        instance_id: "vagrant-1".into(),
        tls: false,
        mtls: None,
    };
    let task = tokio::spawn(tunnel::run(cfg, svc.clone(), std::future::pending()));

    let mut panel = accept_tunnel(&listener, "7.s3cret").await;
    let info = panel
        .get_agent_info(AgentInfoRequest::default())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(info.instance_id, "vagrant-1");

    // Streaming calls go through the tunnel like any direct call.
    let mut s = panel
        .exec_task(ExecTaskRequest {
            command: format!("mkdir -p {}/through", dir.path().display()),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let last = tokio_stream::StreamExt::next(&mut s).await.unwrap().unwrap();
    assert_eq!(last.kind, ExecTaskOutputKind::ExecTaskOutputExit as i32);
    assert!(dir.path().join("through").is_dir());

    // Link cut (NAT reboot, VPN flap): the host redials by itself, with a fresh session.
    drop(s);
    drop(panel);
    let cut = Instant::now();
    let mut again = tokio::time::timeout(Duration::from_secs(8), accept_tunnel(&listener, "7.s3cret"))
        .await
        .expect("host never redialed");
    assert!(
        cut.elapsed() < Duration::from_secs(4),
        "backoff too slow: {:?}",
        cut.elapsed()
    );
    let info = again
        .get_agent_info(AgentInfoRequest::default())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(info.instance_id, "vagrant-1");
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_or_unreachable_panels_are_retried_not_fatal() {
    let (svc, _dir) = start_service().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let cfg = TunnelConfig {
        endpoint: PanelEndpoint::Tcp(addr),
        fallbacks: Vec::new(),
        token: "bad".into(),
        instance_id: "vagrant-1".into(),
        tls: false,
        mtls: None,
    };
    let task = tokio::spawn(tunnel::run(cfg, svc, std::future::pending()));
    // First attempt: panel says no. The host must come back.
    let (stream, _) = listener.accept().await.unwrap();
    read_hello(stream).await.unwrap().reject("bad token").await;
    let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read_hello(stream).await.unwrap().token, "bad");
    task.abort();
}

#[test]
fn backoff_advances_on_a_virtual_clock_and_resets() {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::pause();
            let mut backoff = Backoff::with_seed(Duration::from_secs(1), Duration::from_secs(8), 123);
            for base in [1, 2, 4, 8, 8] {
                let delay = backoff.next_delay();
                assert!((0.75 * f64::from(base)..=1.25 * f64::from(base)).contains(&delay.as_secs_f64()));
                let start = tokio::time::Instant::now();
                tokio::time::sleep(delay).await;
                // The paused timer moves in whole-millisecond ticks and can round up twice.
                assert!((delay..=delay + Duration::from_millis(2)).contains(&start.elapsed()));
            }
            backoff.reset();
            assert!((0.75..=1.25).contains(&backoff.next_delay().as_secs_f64()));
        });
}

/// hyper's default windows let three unread streams starve every other call on the link.
#[tokio::test(flavor = "multi_thread")]
async fn unread_terminal_output_does_not_freeze_the_heartbeat() {
    let dir = tempfile::tempdir().unwrap();
    let config = HostConfig {
        instance_id: "vagrant-1".into(),
        allow_shell: true,
        ..Default::default()
    };
    let svc = Arc::new(HostService::new(policy(dir.path()), config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cfg = TunnelConfig {
        endpoint: PanelEndpoint::Tcp(listener.local_addr().unwrap().to_string()),
        fallbacks: Vec::new(),
        token: "7.s3cret".into(),
        instance_id: "vagrant-1".into(),
        tls: false,
        mtls: None,
    };
    let task = tokio::spawn(tunnel::run(cfg, svc, std::future::pending()));
    let panel = accept_tunnel(&listener, "7.s3cret").await;

    let mut terminals = Vec::new();
    for _ in 0..6 {
        let (input, requests) = tokio::sync::mpsc::channel(4);
        for payload in [
            shell_message::Payload::Open(ShellOpen {
                shell: "sh".into(),
                cols: 80,
                rows: 24,
                ..Default::default()
            }),
            shell_message::Payload::Input(ShellInput {
                data: b"yes unread-output\n".to_vec(),
            }),
        ] {
            input.send(ShellMessage { payload: Some(payload) }).await.unwrap();
        }
        let mut client = panel.clone();
        let requests = tokio_stream::wrappers::ReceiverStream::new(requests);
        let output = tokio::time::timeout(Duration::from_secs(5), client.shell(requests))
            .await
            .expect("terminal never opened")
            .unwrap()
            .into_inner();
        terminals.push((input, output));
    }
    // Long enough for every unread terminal to fill its window.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut client = panel.clone();
    let beat = async move {
        let requests = tokio_stream::once(HeartbeatRequest { seq: 1 });
        client.heartbeat(requests).await.unwrap().into_inner().message().await
    };
    let reply = tokio::time::timeout(Duration::from_secs(3), beat)
        .await
        .expect("heartbeat blocked by unread terminals")
        .unwrap();
    assert_eq!(reply.unwrap().seq, 1);
    drop(terminals);
    task.abort();
}

struct Frames;

impl WsFrames for Frames {
    type Message = Message;

    fn binary(data: Bytes) -> Message {
        Message::Binary(data)
    }

    fn payload(message: Message) -> Payload {
        match message {
            Message::Binary(data) => Payload::Data(data),
            Message::Ping(_) | Message::Pong(_) => Payload::Control,
            Message::Close(_) => Payload::Close,
            _ => Payload::Unexpected,
        }
    }
}

/// A panel's certificates: the acceptor for its side and the identity one host gets.
fn pki() -> (TunnelAcceptor, TunnelMtls) {
    let ca = generate_ca().unwrap();
    let panel = sign_panel_identity(&ca.cert_pem, &ca.key_pem, &["127.0.0.1".into()]).unwrap();
    let host = sign_agent_leaf(&ca.cert_pem, &ca.key_pem, 7, &[]).unwrap();
    let acceptor = TunnelAcceptor::new(&ca.cert_pem, &panel.cert, &panel.key).unwrap();
    let mtls = TunnelMtls {
        ca_pem: ca.cert_pem,
        identity: Some((host.cert, host.key)),
        server_name: None,
    };
    (acceptor, mtls)
}

async fn accept_ws_tunnel(listener: &TcpListener, acceptor: &TunnelAcceptor) -> Client {
    let (stream, _) = listener.accept().await.unwrap();
    let socket = accept_async(stream).await.unwrap();
    let (tls, names) = acceptor.accept(WsIo::<Frames, _>::new(socket)).await.unwrap();
    assert!(names.iter().any(|name| name == "openoxide-agent-7"));
    read_hello(tls).await.unwrap().accept().await.unwrap()
}

fn config(endpoint: PanelEndpoint, mtls: Option<TunnelMtls>) -> TunnelConfig {
    TunnelConfig {
        endpoint,
        fallbacks: Vec::new(),
        token: "7.s3cret".into(),
        instance_id: "vagrant-1".into(),
        tls: mtls.is_some(),
        mtls,
    }
}

async fn ws_endpoint() -> (TcpListener, PanelEndpoint) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    (listener, url.parse().unwrap())
}

#[test]
fn a_bare_address_is_tcp_and_only_secure_urls_leave_the_machine() {
    let parse = |value: &str| value.parse::<PanelEndpoint>().map(|endpoint| endpoint.to_string());
    assert_eq!(
        "panel.example.com:7443".parse(),
        Ok(PanelEndpoint::Tcp("panel.example.com:7443".into()))
    );
    assert!(matches!("[::1]:7443".parse(), Ok(PanelEndpoint::Tcp(_))));
    assert_eq!(
        parse("wss://panel.example.com").unwrap(),
        "wss://panel.example.com:443/agent-tunnel"
    );
    assert_eq!(
        parse("WSS://panel.example.com:8443/proxy/agent-tunnel").unwrap(),
        "wss://panel.example.com:8443/proxy/agent-tunnel"
    );
    assert_eq!(parse("ws://[::1]:8000").unwrap(), "ws://[::1]:8000/agent-tunnel");
    for refused in [
        "ws://panel.example.com/agent-tunnel",
        "https://panel.example.com",
        "wss://user@panel.example.com",
        "wss://",
        "panel.example.com",
        "panel.example.com:7443/agent-tunnel",
    ] {
        assert!(parse(refused).is_err(), "{refused}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_websocket_tunnel_carries_mtls_rpcs_and_heartbeats_and_redials() {
    let (svc, dir) = start_service().await;
    let (acceptor, mtls) = pki();
    let (listener, endpoint) = ws_endpoint().await;
    let task = tokio::spawn(tunnel::run(config(endpoint, Some(mtls)), svc, std::future::pending()));

    let mut panel = accept_ws_tunnel(&listener, &acceptor).await;
    let mut output = panel
        .exec_task(ExecTaskRequest {
            command: format!("mkdir -p {}/through", dir.path().display()),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let last = tokio_stream::StreamExt::next(&mut output).await.unwrap().unwrap();
    assert_eq!(last.kind, ExecTaskOutputKind::ExecTaskOutputExit as i32);
    assert!(dir.path().join("through").is_dir());
    let requests = tokio_stream::iter((1..=3).map(|seq| HeartbeatRequest { seq }));
    let mut replies = panel.heartbeat(requests).await.unwrap().into_inner();
    for seq in 1..=3 {
        assert_eq!(replies.message().await.unwrap().unwrap().seq, seq);
    }

    drop((output, replies, panel));
    let mut again = tokio::time::timeout(Duration::from_secs(8), accept_ws_tunnel(&listener, &acceptor))
        .await
        .expect("host never redialed");
    let info = again
        .get_agent_info(AgentInfoRequest::default())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(info.instance_id, "vagrant-1");
    task.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn endpoints_are_tried_in_order_and_the_first_that_answers_wins() {
    let (svc, _dir) = start_service().await;
    let (acceptor, mtls) = pki();
    let (web, web_endpoint) = ws_endpoint().await;
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = tcp.local_addr().unwrap().to_string();
    let mut cfg = config(PanelEndpoint::Tcp(address), Some(mtls));
    cfg.fallbacks = vec![web_endpoint];
    let task = tokio::spawn(tunnel::run(cfg, svc, std::future::pending()));

    // The primary answers, so the web port is left alone.
    let (stream, _) = tcp.accept().await.unwrap();
    let (tls, _) = acceptor.accept(stream).await.unwrap();
    let mut panel = read_hello(tls).await.unwrap().accept().await.unwrap();
    panel.get_agent_info(AgentInfoRequest::default()).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), web.accept())
            .await
            .is_err()
    );

    // The tunnel port goes away: the next redial reaches the web port instead.
    drop(tcp);
    drop(panel);
    let mut panel = tokio::time::timeout(Duration::from_secs(8), accept_ws_tunnel(&web, &acceptor))
        .await
        .expect("never fell back");
    panel.get_agent_info(AgentInfoRequest::default()).await.unwrap();
    task.abort();
}

/// Without the inner layer a proxy terminating TLS would read the token.
#[tokio::test(flavor = "multi_thread")]
async fn a_websocket_is_never_dialed_without_mtls() {
    let (svc, _dir) = start_service().await;
    let (listener, endpoint) = ws_endpoint().await;
    let task = tokio::spawn(tunnel::run(config(endpoint, None), svc, std::future::pending()));
    assert!(
        tokio::time::timeout(Duration::from_secs(3), listener.accept())
            .await
            .is_err()
    );
    task.abort();
}
