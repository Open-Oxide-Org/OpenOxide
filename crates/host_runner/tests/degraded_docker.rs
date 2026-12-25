//! A slow or hung Docker costs only what it touches, against a fake Docker socket.
mod common;

use agent_grpc::v1::*;
use common::{TestHost, start_host_with};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::time::{sleep, timeout};

const SAMPLE: &str = r#"{"cpu_stats":{"cpu_usage":{"total_usage":120},"online_cpus":2,"system_cpu_usage":2000},"precpu_stats":{"cpu_usage":{"total_usage":100},"system_cpu_usage":1000},"memory_stats":{"usage":1000,"limit":2000}}"#;
/// Longer than any gap between samples that the slow listing could be hiding in.
const LIST_DELAY: Duration = Duration::from_millis(2500);

#[derive(Default)]
struct Docker {
    containers: Vec<&'static str>,
    /// Containers whose inspection and stats requests are never answered.
    hung: Vec<&'static str>,
    /// How long `/containers/json` takes to answer.
    list_delay_ms: AtomicU64,
    lists: AtomicUsize,
    changed: tokio::sync::Notify,
}

async fn serve(docker: Arc<Docker>, stream: UnixStream) {
    let mut stream = BufReader::new(stream);
    let mut request = String::new();
    stream.read_line(&mut request).await.unwrap();
    let mut header = String::new();
    while stream.read_line(&mut header).await.unwrap() > 0 && header != "\r\n" {
        header.clear();
    }
    let mut stream = stream.into_inner();
    let path = request.split_whitespace().nth(1).unwrap();
    if path == "/containers/json" {
        docker.lists.fetch_add(1, Ordering::SeqCst);
        sleep(Duration::from_millis(docker.list_delay_ms.load(Ordering::SeqCst))).await;
        let list: Vec<String> = docker
            .containers
            .iter()
            .map(|id| format!(r#"{{"Id":"{id}","Names":["/app-{id}"]}}"#))
            .collect();
        return reply(stream, &format!("[{}]", list.join(","))).await;
    }
    if path.starts_with("/events?") {
        let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        stream.write_all(header.as_bytes()).await.unwrap();
        loop {
            docker.changed.notified().await;
            if stream.write_all(b"3\r\n{}\n\r\n").await.is_err() {
                return;
            }
        }
    }
    if docker.hung.iter().any(|id| path.contains(id)) {
        let _ = stream.read(&mut [0u8; 1]).await;
        return;
    }
    if path.ends_with("/stats?stream=true") {
        let header = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
        stream.write_all(header.as_bytes()).await.unwrap();
        let line = format!("{SAMPLE}\n");
        let chunk = format!("{:x}\r\n{line}\r\n", line.len());
        while stream.write_all(chunk.as_bytes()).await.is_ok() {
            sleep(Duration::from_millis(100)).await;
        }
        return;
    }
    if path.contains("/stats?") {
        return reply(stream, SAMPLE).await;
    }
    reply(stream, "{}").await;
}

/// The host may have given up already.
async fn reply(mut stream: UnixStream, body: &str) {
    let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let _ = stream.write_all(response.as_bytes()).await;
}

async fn start(docker: Docker) -> (TestHost, Arc<Docker>, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("docker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let docker = Arc::new(docker);
    let serving = docker.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(serve(serving.clone(), stream));
        }
    });
    let host = start_host_with(false, |policy| {
        policy.unix_sockets = vec![socket];
        policy.bin_dirs.clear();
    })
    .await;
    (host, docker, directory)
}

async fn snapshot(host: &mut TestHost) -> Result<Vec<String>, tonic::Status> {
    let mut frames = host
        .client
        .stream_container_stats(StreamStatsRequest::default())
        .await?
        .into_inner();
    let mut names = Vec::new();
    while let Some(frame) = frames.message().await? {
        let stats: serde_json::Value = serde_json::from_str(&frame.json_line).unwrap();
        names.push(stats["Name"].as_str().unwrap().to_string());
    }
    names.sort();
    Ok(names)
}

#[tokio::test]
async fn a_hung_container_is_left_out_of_the_snapshot_and_the_others_are_reported() {
    let (mut host, _, _directory) = start(Docker {
        containers: vec!["aa11", "bb22", "cc33"],
        hung: vec!["bb22"],
        ..Default::default()
    })
    .await;

    let names = timeout(Duration::from_secs(15), snapshot(&mut host))
        .await
        .expect("the snapshot did not end")
        .unwrap();

    assert_eq!(names, ["app-aa11", "app-cc33"]);
}

#[tokio::test]
async fn a_snapshot_in_which_no_container_answers_is_an_error() {
    let (mut host, _, _directory) = start(Docker {
        containers: vec!["bb22"],
        hung: vec!["bb22"],
        ..Default::default()
    })
    .await;

    let error = snapshot(&mut host).await.unwrap_err();

    assert_eq!(error.code(), tonic::Code::Unavailable);
}

#[tokio::test]
async fn a_slow_listing_does_not_pause_the_container_stats_stream() {
    let (mut host, docker, _directory) = start(Docker {
        containers: vec!["aa11"],
        ..Default::default()
    })
    .await;
    let mut frames = host
        .client
        .stream_container_stats(StreamStatsRequest {
            stream: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    frames.message().await.unwrap().unwrap();

    docker
        .list_delay_ms
        .store(LIST_DELAY.as_millis() as u64, Ordering::SeqCst);
    docker.changed.notify_one();

    // Read on until the slow listing has been asked for and has had time to finish.
    let started = Instant::now();
    while started.elapsed() < LIST_DELAY + Duration::from_millis(1500) {
        timeout(Duration::from_secs(1), frames.message())
            .await
            .expect("the stream paused while Docker was listing")
            .unwrap()
            .unwrap();
    }
    assert!(
        docker.lists.load(Ordering::SeqCst) >= 2,
        "the slow listing never happened"
    );
}

#[tokio::test]
async fn a_slow_listing_does_not_delay_server_metrics_samples() {
    let (mut host, docker, _directory) = start(Docker {
        containers: vec!["aa11"],
        list_delay_ms: AtomicU64::new(LIST_DELAY.as_millis() as u64),
        ..Default::default()
    })
    .await;
    let mut points = host
        .client
        .stream_server_metrics(GetMetricsRequest::default())
        .await
        .unwrap()
        .into_inner();

    // The first sample follows one tick after priming, well before the listing answers.
    let first = timeout(Duration::from_secs(2), points.message())
        .await
        .expect("the first sample waited for Docker")
        .unwrap()
        .unwrap();
    assert_eq!(first.containers_running, None);

    let counted = timeout(Duration::from_secs(5), async {
        loop {
            if let Some(running) = points.message().await.unwrap().unwrap().containers_running {
                return running;
            }
        }
    })
    .await
    .expect("the count never arrived");
    assert_eq!(counted, 1);
    assert_eq!(docker.lists.load(Ordering::SeqCst), 1);
}
