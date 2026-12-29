//! Failures that once froze the host or let a call outlive its limits.
mod common;
use agent_proto::rpc::*;
use common::*;
use host_runner::capabilities::exec::{self, ExecError, ExecRequest, Policy};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// One worker thread, like the daemon: a blocking write on it would stall every other call.
#[tokio::test]
async fn a_large_paste_into_a_busy_shell_does_not_block_other_calls() {
    let h = start_host(true).await;
    let (input, requests) = mpsc::channel(32);
    let open = ShellOpen {
        cols: 80,
        rows: 24,
        ..Default::default()
    };
    let mut output = h.client.shell(open, requests).await.unwrap();
    tokio::spawn(async move { while let Ok(Some(_)) = output.message().await {} });

    let send = ShellMessage::Input;
    input.send(send(b"stty raw -echo; sleep 20\n".to_vec())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    input.send(send(vec![b'x'; 200 * 1024])).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    tokio::time::timeout(Duration::from_secs(2), h.client.get_server_metrics())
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
