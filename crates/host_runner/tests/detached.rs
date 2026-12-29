//! Detached commands: what the host keeps while nobody listens, and who may rejoin.

mod common;

use agent_proto::Code;
use agent_proto::rpc::{AttachExecRequest, CancelExecRequest, ExecTaskOutput, ExecTaskOutputKind, RunScriptRequest};
use common::start_host;
use std::time::Duration;
use tokio_stream::StreamExt;

fn script(id: &str, script: &str, detach: bool) -> RunScriptRequest {
    RunScriptRequest {
        script: script.into(),
        stdin: Vec::new(),
        timeout_seconds: 30,
        command_id: id.into(),
        detach,
    }
}

async fn collect(mut stream: agent_proto::Streaming<ExecTaskOutput>) -> Vec<ExecTaskOutput> {
    let mut frames = Vec::new();
    while let Some(frame) = stream.next().await {
        frames.push(frame.unwrap());
    }
    frames
}

#[tokio::test]
async fn unread_output_is_bounded_and_the_exit_status_is_kept() {
    let host = start_host(true).await;
    let done = host.root.join("done");
    let work = format!(
        "sleep 0.3; head -c 2000000 /dev/zero; printf tail; touch {}",
        done.display()
    );

    drop(host.client.run_script(script("big", &work, true)).await.unwrap());
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("an abandoned stream must not stall the command");
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rejoin = AttachExecRequest {
        command_id: "big".into(),
        after_seq: 0,
    };
    let frames = collect(host.client.attach_exec(rejoin).await.unwrap()).await;

    let kept: usize = frames.iter().map(|frame| frame.data.len()).sum();
    assert!(kept <= 256 * 1024, "{kept}");
    let output: Vec<u8> = frames.iter().flat_map(|frame| frame.data.clone()).collect();
    assert!(output.ends_with(b"tail"));
    let last = frames.last().unwrap();
    assert_eq!(last.kind, ExecTaskOutputKind::Exit);
    assert_eq!(last.exit_code, 0);
}

#[tokio::test]
async fn cancelling_ends_a_detached_command() {
    let host = start_host(true).await;
    let stream = host.client.run_script(script("long", "sleep 30", true)).await.unwrap();

    host.client
        .cancel_exec(CancelExecRequest {
            command_id: "long".into(),
        })
        .await
        .unwrap();

    let frames = tokio::time::timeout(Duration::from_secs(5), collect(stream))
        .await
        .expect("cancel kills the command");
    assert_eq!(frames.last().unwrap().kind, ExecTaskOutputKind::Error);
}

#[tokio::test]
async fn only_detached_commands_can_be_rejoined_and_shells_must_be_allowed() {
    let host = start_host(true).await;
    let stream = host.client.run_script(script("plain", "true", false)).await.unwrap();
    collect(stream).await;
    let status = host
        .client
        .attach_exec(AttachExecRequest {
            command_id: "plain".into(),
            after_seq: 0,
        })
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::NotFound);

    let closed = start_host(false).await;
    let status = closed
        .client
        .run_script(script("refused", "true", true))
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::PermissionDenied);
}
