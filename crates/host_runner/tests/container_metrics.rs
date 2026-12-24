mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_grpc::v1::StreamStatsRequest;
use common::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use wasm_monitor::docker_stats::{Container, ContainerHealth, ContainerState, Details};

const STATS: &str = r#"{"cpu_stats":{"cpu_usage":{"total_usage":120},"online_cpus":2,"system_cpu_usage":2000},"precpu_stats":{"cpu_usage":{"total_usage":100},"system_cpu_usage":1000},"memory_stats":{"usage":1000,"limit":2000},"networks":{"eth0":{"rx_bytes":10,"tx_bytes":20}},"blkio_stats":{"io_service_bytes_recursive":[{"op":"Read","value":30},{"op":"Write","value":40}]}}"#;
const INSPECT: &str =
    r#"{"RestartCount":3,"State":{"StartedAt":"2026-12-01T10:00:00Z","Health":{"Status":"starting"}}}"#;

/// A Docker socket with one container; returns how often it was inspected.
fn docker(socket: &Path) -> Arc<AtomicUsize> {
    let listener = UnixListener::bind(socket).unwrap();
    let inspections = Arc::new(AtomicUsize::new(0));
    let counted = inspections.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut first_line = String::new();
            stream.read_line(&mut first_line).await.unwrap();
            loop {
                let mut header = String::new();
                if stream.read_line(&mut header).await.unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            let body = match first_line.split_whitespace().nth(1).unwrap() {
                "/containers/json" => {
                    r#"[{"Id":"ab12","Names":["/web"],"State":"running","Status":"Up 2 hours (unhealthy)"}]"#
                }
                "/containers/ab12/json" => {
                    counted.fetch_add(1, Ordering::SeqCst);
                    INSPECT
                }
                _ => STATS,
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            stream.get_mut().write_all(response.as_bytes()).await.unwrap();
        }
    });
    inspections
}

#[tokio::test]
async fn stats_lines_carry_state_and_an_inspection_made_at_most_once_a_minute() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("docker.sock");
    let inspections = docker(&socket);
    let mut host = start_host_with(false, |policy| {
        policy.unix_sockets = vec![socket.clone()];
        policy.bin_dirs.clear();
    })
    .await;

    for _ in 0..2 {
        let mut frames = host
            .client
            .stream_container_stats(StreamStatsRequest::default())
            .await
            .unwrap()
            .into_inner();
        let line = frames.message().await.unwrap().unwrap().json_line;
        let line: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(line["NetIO"], "10B / 20B");
        assert_eq!(line["BlockIO"], "30B / 40B");
        assert_eq!(line["State"], "running");
        assert_eq!(line["Health"], "unhealthy", "the list is fresher than the inspection");
        assert_eq!(line["RestartCount"], 3);
        assert_eq!(line["StartedAt"], "2026-12-01T10:00:00Z");
    }
    assert_eq!(inspections.load(Ordering::SeqCst), 1);
}

fn listed(json: &str) -> Details {
    serde_json::from_str::<Container>(json).unwrap().details()
}

#[test]
fn health_comes_from_the_health_field_or_the_status_text() {
    let field = listed(r#"{"Id":"a","Names":[],"State":"running","Health":{"Status":"healthy"}}"#);
    assert_eq!(field.health, Some(ContainerHealth::Healthy));
    assert_eq!(field.state, Some(ContainerState::Running));

    let text = listed(r#"{"Id":"a","Names":[],"Status":"Up 3 seconds (health: starting)"}"#);
    assert_eq!(text.health, Some(ContainerHealth::Starting));

    let unchecked = listed(r#"{"Id":"a","Names":[],"Status":"Up 2 hours","Health":{"Status":"none"}}"#);
    assert_eq!(unchecked, Details::default());
}
