//! `RunTask` on a real host. No task here prunes anything: the host runs this machine's Docker.

mod common;

use agent_proto::rpc::*;
use agent_proto::{Code, Streaming};
use common::*;
use host_tasks::{CleanupServer, HostTask, TaskEvent};
use tokio_stream::StreamExt;

/// Reads the disk usage and nothing else.
fn read_only() -> Vec<u8> {
    let task = HostTask::from(CleanupServer {
        targets: Vec::new(),
        proxy_container: "proxy".into(),
    });
    serde_json::to_vec(&task).unwrap()
}

fn request(stdin: Vec<u8>, command_id: &str) -> RunTaskRequest {
    RunTaskRequest {
        stdin,
        // `docker system df` alone takes minutes on a host with large volumes.
        timeout_seconds: 600,
        command_id: command_id.into(),
        detach: true,
    }
}

async fn frames(mut stream: Streaming<ExecTaskOutput>) -> Vec<ExecTaskOutput> {
    let mut frames = Vec::new();
    while let Some(frame) = stream.next().await {
        frames.push(frame.unwrap());
    }
    frames
}

fn events(frames: &[ExecTaskOutput]) -> Vec<TaskEvent> {
    frames
        .iter()
        .filter(|frame| frame.kind == ExecTaskOutputKind::Stdout)
        .map(|frame| serde_json::from_slice(&frame.data).unwrap())
        .collect()
}

#[tokio::test]
async fn a_task_streams_its_events_and_can_be_replayed() {
    let h = start_host(true).await;

    let stream = h.client.run_task(request(read_only(), "task-1")).await.unwrap();
    let first = frames(stream).await;

    let seen = events(&first);
    assert!(matches!(seen.first(), Some(TaskEvent::Step { .. })), "{seen:?}");
    assert!(matches!(seen.last(), Some(TaskEvent::Done { .. })), "{seen:?}");
    let exit = first.last().unwrap();
    assert_eq!((exit.kind, exit.exit_code), (ExecTaskOutputKind::Exit, 0));

    let attach = AttachExecRequest {
        command_id: "task-1".into(),
        after_seq: 0,
    };
    let replayed = frames(h.client.attach_exec(attach).await.unwrap()).await;
    assert_eq!(events(&replayed), seen);

    let again = h.client.run_task(request(read_only(), "task-1")).await.unwrap_err();
    assert_eq!(again.code(), Code::AlreadyExists);
}

#[tokio::test]
async fn an_unknown_task_is_unimplemented() {
    let h = start_host(true).await;

    let unknown = br#"{"task":"from_a_newer_panel"}"#.to_vec();
    let refused = h.client.run_task(request(unknown, "task-2")).await.unwrap_err();

    assert_eq!(refused.code(), Code::Unimplemented);
}

#[tokio::test]
async fn a_host_without_shells_runs_no_task() {
    let h = start_host(false).await;

    let refused = h.client.run_task(request(read_only(), "task-3")).await.unwrap_err();

    assert_eq!(refused.code(), Code::PermissionDenied);
}
