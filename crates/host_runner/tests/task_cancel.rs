//! Cancelling a task stops it on the host. It pulls from a registry that never answers, so Docker
//! is left as it was.

mod common;

use std::time::Duration;

use agent_proto::rpc::*;
use common::*;
use host_tasks::{HostTask, PullImage};
use tokio_stream::StreamExt;

#[tokio::test]
async fn a_cancelled_task_ends_and_can_be_waited_for() {
    let registry = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let image = format!(
        "127.0.0.1:{}/openoxide-test/absent:0",
        registry.local_addr().unwrap().port()
    );
    let task = serde_json::to_vec(&HostTask::from(PullImage { image })).unwrap();
    let h = start_host(true).await;
    let request = RunTaskRequest {
        stdin: task,
        timeout_seconds: 60,
        command_id: "pull-1".into(),
        detach: true,
    };
    let mut running = h.client.run_task(request).await.unwrap();
    running.next().await.expect("the task says what it is doing").unwrap();

    let cancel = CancelExecRequest {
        command_id: "pull-1".into(),
    };
    h.client.cancel_exec(cancel).await.unwrap();
    let attach = AttachExecRequest {
        command_id: "pull-1".into(),
        after_seq: 0,
    };
    let replayed = h.client.attach_exec(attach).await.unwrap();
    let frames: Vec<_> = tokio::time::timeout(Duration::from_secs(5), replayed.collect())
        .await
        .expect("a cancelled task ends");

    let last = frames.last().unwrap().as_ref().unwrap();
    assert_eq!(last.kind, ExecTaskOutputKind::Error, "{last:?}");
}
