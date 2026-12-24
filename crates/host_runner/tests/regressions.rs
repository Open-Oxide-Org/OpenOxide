//! Failures that once froze the host or let a call outlive its limits.
mod common;
use agent_grpc::v1::*;
use common::*;
use host_runner::capabilities::exec::{self, ExecError, ExecRequest, Policy};
use host_runner::capabilities::http::{self, HttpError, HttpRequest};
use host_runner::listen::require_auth;
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

/// One worker thread, like the daemon: a blocking write on it would stall every other call.
#[tokio::test]
async fn a_large_paste_into_a_busy_shell_does_not_block_other_calls() {
    let mut h = start_host(true).await;
    let (input, requests) = mpsc::channel(32);
    let open = shell_message::Payload::Open(ShellOpen {
        cols: 80,
        rows: 24,
        ..Default::default()
    });
    input.send(ShellMessage { payload: Some(open) }).await.unwrap();
    let mut output = h
        .client
        .shell(ReceiverStream::new(requests))
        .await
        .unwrap()
        .into_inner();
    tokio::spawn(async move { while let Ok(Some(_)) = output.message().await {} });

    let send = |data: Vec<u8>| ShellMessage {
        payload: Some(shell_message::Payload::Input(ShellInput { data })),
    };
    input.send(send(b"stty raw -echo; sleep 20\n".to_vec())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    input.send(send(vec![b'x'; 200 * 1024])).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    tokio::time::timeout(
        Duration::from_secs(2),
        h.client.get_agent_info(AgentInfoRequest::default()),
    )
    .await
    .expect("the host stopped answering during the paste")
    .unwrap();
}

#[test]
fn a_timeout_kills_background_children_holding_the_output_pipes() {
    let bin = tempfile::tempdir().unwrap();
    let docker = bin.path().join("docker");
    std::fs::write(&docker, "#!/bin/sh\nsleep 8 &\nexit 0\n").unwrap();
    std::fs::set_permissions(&docker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let policy = Policy {
        bin_dirs: vec![bin.path().to_path_buf()],
        ..Default::default()
    };
    let request = ExecRequest {
        program: "docker".into(),
        args: vec!["ps".into()],
        stdin: None,
        timeout_ms: None,
        cwd: None,
        stream: false,
    };

    let started = Instant::now();
    let result = exec::run(&policy, &request, Duration::from_secs(1), 1024);

    assert!(matches!(result, Err(ExecError::Timeout)), "{result:?}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
}

fn fetch(reply: &'static str) -> Result<Vec<u8>, HttpError> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _ = socket.read(&mut [0u8; 4096]).unwrap();
        socket.write_all(reply.as_bytes()).unwrap();
    });
    let request: HttpRequest = serde_json::from_value(serde_json::json!({"host": host, "path": "/"})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = http::request_body(&Policy::default(), &request, deadline, &|| false);
    server.join().unwrap();
    result.map(|(_, body, _)| body)
}

#[test]
fn a_reply_cut_short_is_an_error() {
    for reply in [
        // Between chunks, inside one, and short of the declared length.
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab",
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc",
    ] {
        let result = fetch(reply);
        assert!(matches!(result, Err(HttpError::Truncated(_))), "{reply:?}: {result:?}");
    }
    assert_eq!(
        fetch("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc").unwrap(),
        b"abc"
    );
}

#[test]
fn only_loopback_may_listen_without_authentication() {
    let public = "0.0.0.0:50051".parse().unwrap();
    assert!(require_auth("127.0.0.1:50051".parse().unwrap(), false, false).is_ok());
    assert!(require_auth("[::1]:50051".parse().unwrap(), false, false).is_ok());
    assert!(require_auth(public, false, false).is_err());
    assert!(require_auth(public, true, false).is_ok());
    assert!(require_auth(public, false, true).is_ok());
}
