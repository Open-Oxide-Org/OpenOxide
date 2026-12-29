mod common;
#[path = "../../os/tests/common/fake_docker.rs"]
mod fake_docker;

use agent_proto::rpc::*;
use common::*;
use fake_docker::FakeExec;
use std::time::Duration;
use tokio_stream::StreamExt;

const LIMIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn container_shell_streams_over_the_docker_socket() {
    let directory = tempfile::tempdir().unwrap();
    let fake = FakeExec {
        exit_code: 7,
        ..Default::default()
    };
    let socket = fake.serve(directory.path());
    let h = start_host_with(true, |policy| policy.unix_sockets = vec![socket]).await;

    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let open = ShellOpen {
        container: "web".into(),
        cols: 100,
        rows: 30,
        ..Default::default()
    };
    let mut out = h.client.shell(open, rx).await.unwrap();
    for input in ["ping\n", "exit\n"] {
        tx.send(ShellMessage::Input(input.into())).await.unwrap();
        if input == "exit\n" {
            break;
        }
        let mut seen = String::new();
        while !seen.contains("ping") {
            let next = tokio::time::timeout(LIMIT, out.next()).await.expect("output");
            if let ShellMessage::Output(data) = next.unwrap().unwrap() {
                seen.push_str(&String::from_utf8_lossy(&data));
            }
        }
    }
    let mut code = None;
    while let Some(next) = tokio::time::timeout(LIMIT, out.next()).await.expect("exit") {
        if let ShellMessage::Exit { exit_code } = next.unwrap() {
            code = Some(exit_code);
        }
    }
    assert_eq!(code, Some(7));
    assert!(fake.requested("POST /v1.45/containers/web/exec "));
}
