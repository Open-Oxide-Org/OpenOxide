//! `tail_unit_log` sends a unit's output as it is written.

mod common;
use agent_proto::rpc::*;
use agent_proto::{Code, Streaming};
use common::*;
use host_runner::service::{HostConfig, HostService};
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

const UNIT: &str = "openoxide-pkg-abc123";

async fn next(stream: &mut Streaming<UnitLogChunk>) -> (u64, String) {
    let chunk = tokio::time::timeout(Duration::from_secs(5), stream.message())
        .await
        .expect("a chunk in time")
        .unwrap()
        .unwrap();
    (chunk.offset, String::from_utf8(chunk.data).unwrap())
}

#[tokio::test]
async fn lines_arrive_as_they_are_written() {
    let dir = tempfile::tempdir().unwrap();
    let config = HostConfig {
        unit_log_dir: dir.path().into(),
        ..Default::default()
    };
    let linked = link(Arc::new(HostService::new(policy(dir.path()), config))).await;
    let request = TailUnitLogRequest {
        unit: UNIT.into(),
        from: 4,
    };
    // The file is not there yet.
    let mut stream = linked.client.tail_unit_log(request).await.unwrap();

    let mut log = std::fs::File::create(dir.path().join(format!("{UNIT}.log"))).unwrap();
    log.write_all(b"old\nfirst\n").unwrap();
    assert_eq!(next(&mut stream).await, (4, "first\n".to_string()));
    log.write_all(b"second\n").unwrap();
    assert_eq!(next(&mut stream).await, (10, "second\n".to_string()));
}

#[tokio::test]
async fn only_panel_unit_logs_are_read() {
    let host = start_host(false).await;
    for unit in ["sshd", "openoxide-pkg-", "openoxide-pkg-../../etc/shadow"] {
        let request = TailUnitLogRequest {
            unit: unit.into(),
            from: 0,
        };
        let refused = host.client.tail_unit_log(request).await.unwrap_err();
        assert_eq!(refused.code(), Code::PermissionDenied, "{unit}");
    }
}

#[tokio::test]
async fn the_panel_writes_only_its_own_logs() {
    let dir = tempfile::tempdir().unwrap();
    let config = HostConfig {
        unit_log_dir: dir.path().into(),
        ..Default::default()
    };
    let linked = link(Arc::new(HostService::new(policy(dir.path()), config))).await;
    let write = |unit: &str, offset, data: &str| {
        linked.client.write_unit_log(WriteUnitLogRequest {
            unit: unit.into(),
            offset,
            data: data.into(),
            remove: false,
        })
    };
    let unit = "openoxide-log-deployments-7-abc";

    write(unit, Some(0), "one\ntwo\n").await.unwrap();
    write(unit, None, "three\n").await.unwrap();
    write(unit, Some(4), "2\n").await.unwrap();

    let path = dir.path().join(format!("{unit}.log"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "one\n2\n");
    let removal = WriteUnitLogRequest {
        unit: unit.into(),
        remove: true,
        ..Default::default()
    };
    let past = write(unit, Some(99), "x").await.unwrap_err();
    assert_eq!(past.code(), Code::FailedPrecondition);
    linked.client.write_unit_log(removal).await.unwrap();
    assert!(!dir.path().join(format!("{unit}.log")).exists());
    for unit in ["sshd", "openoxide-pkg-abc", "openoxide-log-../../etc/shadow"] {
        let refused = write(unit, None, "x").await.unwrap_err();
        assert_eq!(refused.code(), Code::PermissionDenied, "{unit}");
    }
}
