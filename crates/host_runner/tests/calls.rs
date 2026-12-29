use std::os::unix::fs::PermissionsExt;
mod common;
use agent_proto::rpc::*;
use common::*;
use host_runner::hash::sha256_hex;
use tokio_stream::StreamExt;

#[tokio::test]
async fn exec_task_runs_allow_listed_commands() {
    let h = start_host(false).await;
    let collect = |mut s: agent_proto::Streaming<ExecTaskOutput>| async move {
        let mut frames = vec![];
        while let Some(f) = s.next().await {
            frames.push(f.unwrap());
        }
        frames
    };
    let frames = collect(
        h.client
            .exec_task(ExecTaskRequest {
                command: "test -d /tmp".into(),
                ..Default::default()
            })
            .await
            .unwrap(),
    )
    .await;
    let exit = frames.last().unwrap();
    assert_eq!((exit.kind, exit.exit_code), (ExecTaskOutputKind::Exit, 0));

    let frames = collect(
        h.client
            .exec_task(ExecTaskRequest {
                command: "test -d /definitely/missing".into(),
                ..Default::default()
            })
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(frames.last().unwrap().exit_code, 1);

    let dest = h.root.join("out.txt");
    let req = ExecTaskRequest {
        command: format!("tee {}", dest.display()),
        stdin: b"piped".to_vec(),
        ..Default::default()
    };
    let frames = collect(h.client.exec_task(req).await.unwrap()).await;
    assert_eq!(frames.first().unwrap().data, b"piped");
    assert_eq!(std::fs::read_to_string(dest).unwrap(), "piped");

    let err = h
        .client
        .exec_task(ExecTaskRequest {
            command: "sh -c id".into(),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), agent_proto::Code::PermissionDenied);
}

#[tokio::test]
async fn shell_pty_round_trip() {
    let h = start_host(true).await;
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let open = ShellOpen {
        shell: "sh".into(),
        cols: 100,
        rows: 30,
        ..Default::default()
    };
    let mut out = h.client.shell(open, rx).await.unwrap();
    tx.send(ShellMessage::Input(b"stty size; echo $((6*7))\n".to_vec()))
        .await
        .unwrap();

    let mut seen = String::new();
    while !(seen.contains("30 100") && seen.contains("\r\n42")) {
        let message = tokio::time::timeout(std::time::Duration::from_secs(10), out.next())
            .await
            .expect("pty output")
            .unwrap()
            .unwrap();
        if let ShellMessage::Output(data) = message {
            seen.push_str(&String::from_utf8_lossy(&data));
        }
    }
    tx.send(ShellMessage::Resize { cols: 80, rows: 24 }).await.unwrap();
    tx.send(ShellMessage::Input(b"stty size\nexit 3\n".to_vec()))
        .await
        .unwrap();
    let mut code = None;
    while let Some(message) = tokio::time::timeout(std::time::Duration::from_secs(10), out.next())
        .await
        .expect("exit")
    {
        match message.unwrap() {
            ShellMessage::Output(data) => seen.push_str(&String::from_utf8_lossy(&data)),
            ShellMessage::Exit { exit_code } => {
                code = Some(exit_code);
                break;
            }
            _ => {}
        }
    }
    assert_eq!(code, Some(3));
    assert!(seen.contains("24 80"), "resize not applied: {seen:?}");
}

#[tokio::test]
async fn shell_is_denied_unless_enabled() {
    let h = start_host(false).await;
    let (_tx, rx) = tokio::sync::mpsc::channel(1);
    let err = h.client.shell(ShellOpen::default(), rx).await.err().unwrap();
    assert_eq!(err.code(), agent_proto::Code::PermissionDenied);
}

#[tokio::test]
async fn upload_file_is_atomic_verified_and_rooted() {
    let h = start_host(false).await;
    let data = b"payload".to_vec();
    let upload = async |destination: String, sha256: String| {
        let header = FileUploadHeader {
            destination,
            total_size: data.len() as u64,
            checksum_sha256: sha256,
        };
        h.client.upload_file(header, &data).await
    };
    let dest = h.root.join("sub/file.bin");
    let res = upload(dest.display().to_string(), sha256_hex(&data)).await.unwrap();
    assert_eq!(res.bytes_written, 7);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o644);

    let bad = upload(h.root.join("bad").display().to_string(), sha256_hex(b"x"))
        .await
        .unwrap_err();
    assert_eq!(bad.code(), agent_proto::Code::DataLoss);
    assert!(!h.root.join("bad").exists());
    let outside = upload("/etc/evil".into(), String::new()).await.unwrap_err();
    assert_eq!(outside.code(), agent_proto::Code::PermissionDenied);
}

#[tokio::test]
async fn server_metrics_come_from_the_native_sampler() {
    let h = start_host(false).await;
    let r = h.client.get_server_metrics().await.unwrap();
    let p = &r.metrics[0];
    assert!(
        p.mem_total_gb > 0.0 && p.disk_total_gb > 0.0 && (0.0..=100.0).contains(&p.cpu),
        "{p:?}"
    );
}

#[tokio::test]
async fn container_stats_use_the_docker_socket_and_preserve_wire_format() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("docker.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let server = tokio::spawn(async move {
        let mut readings = 0u64;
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
            let reading;
            let (status, body) = match first_line.split_whitespace().nth(1).unwrap() {
                "/containers/json" | "/containers/json?all=true" => (
                    "200 OK",
                    r#"[{"Id":"ab12","Names":["/42-api-1"]},{"Id":"dead","Names":["/gone"]}]"#,
                ),
                "/containers/ab12/stats?stream=false" => (
                    "200 OK",
                    r#"{"cpu_stats":{"cpu_usage":{"total_usage":120},"online_cpus":2,"system_cpu_usage":2000},"precpu_stats":{"cpu_usage":{"total_usage":100},"system_cpu_usage":1000},"memory_stats":{"usage":1000,"limit":2000,"stats":{"inactive_file":250}}}"#,
                ),
                // Each reading is 4% of two cores past the one before it.
                "/containers/ab12/stats?stream=false&one-shot=true" => {
                    readings += 1;
                    reading = format!(
                        r#"{{"cpu_stats":{{"cpu_usage":{{"total_usage":{}}},"online_cpus":2,"system_cpu_usage":{}}},"memory_stats":{{"usage":1000,"limit":2000,"stats":{{"inactive_file":250}}}}}}"#,
                        100 + 20 * readings,
                        1000 * readings
                    );
                    ("200 OK", reading.as_str())
                }
                "/containers/dead/stats?stream=false"
                | "/containers/dead/stats?stream=false&one-shot=true"
                | "/containers/dead/json" => ("404 Not Found", "{}"),
                "/containers/ab12/json" => ("200 OK", r#"{"RestartCount":0}"#),
                path => panic!("unexpected Docker API path {path}"),
            };
            let response = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            stream.get_mut().write_all(response.as_bytes()).await.unwrap();
        }
    });
    let host = start_host_with(false, |policy| {
        policy.unix_sockets = vec![directory.path().join("missing.sock"), socket.clone()];
        policy.bin_dirs.clear();
    })
    .await;
    let assert_stats = |line: &str| {
        let stats: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(stats["Name"], "42-api-1");
        assert_eq!(stats["CPUPerc"], "4.00%");
        assert_eq!(stats["MemUsage"], "750B / 2000B");
    };
    let mut response = host
        .client
        .stream_container_stats(StreamStatsRequest::default())
        .await
        .unwrap();
    assert_stats(&response.message().await.unwrap().unwrap().json_line);
    assert!(response.message().await.unwrap().is_none());

    // A later snapshot compares with the earlier reading instead of waiting for a second one.
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    let started = std::time::Instant::now();
    let mut response = host
        .client
        .stream_container_stats(StreamStatsRequest::default())
        .await
        .unwrap();
    assert_stats(&response.message().await.unwrap().unwrap().json_line);
    assert!(response.message().await.unwrap().is_none());
    assert!(started.elapsed() < std::time::Duration::from_millis(800));

    server.abort();
}

/// A host whose `docker` is a script that writes its last argument after a delay.
async fn host_with_slow_docker() -> (TestHost, tempfile::TempDir) {
    use std::os::unix::fs::PermissionsExt;

    let bin = tempfile::tempdir().unwrap();
    let docker = bin.path().join("docker");
    std::fs::write(&docker, "#!/bin/sh\nsleep 1\necho ran >> \"$2\"\n").unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = bin.path().to_path_buf();
    let host = start_host_with(false, |policy| policy.bin_dirs = vec![path]).await;
    (host, bin)
}

#[tokio::test]
async fn dropping_the_exec_stream_kills_the_process_group() {
    let (h, _bin) = host_with_slow_docker().await;
    let marker = h.root.join("marker");

    let stream = h
        .client
        .exec_task(ExecTaskRequest {
            command: format!("docker build {}", marker.display()),
            ..Default::default()
        })
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    drop(stream);
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

    assert!(!marker.exists());
}

#[tokio::test]
async fn a_command_id_is_executed_once() {
    let (h, _bin) = host_with_slow_docker().await;
    let marker = h.root.join("marker");
    let request = ExecTaskRequest {
        command: format!("docker build {}", marker.display()),
        command_id: "7:once".into(),
        ..Default::default()
    };

    let mut stream = h.client.exec_task(request.clone()).await.unwrap();
    let again = h.client.exec_task(request).await.unwrap_err();
    while stream.next().await.is_some() {}

    assert_eq!(again.code(), agent_proto::Code::AlreadyExists);
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "ran\n");
}

#[tokio::test]
async fn an_uploaded_archive_unpacks_and_is_removed_over_exec_task() {
    let h = start_host(false).await;
    let source = h.root.join("src");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("Dockerfile"), "FROM scratch\n").unwrap();
    let archive = h.root.join("site.tar");
    let made = std::process::Command::new("tar")
        .args(["-cf"])
        .arg(&archive)
        .arg("-C")
        .arg(&source)
        .arg(".")
        .status()
        .unwrap();
    assert!(made.success());
    let bytes = std::fs::read(&archive).unwrap();
    std::fs::remove_file(&archive).unwrap();

    let remote = h.root.join("apps/1.upload.tar");
    let header = FileUploadHeader {
        destination: remote.display().to_string(),
        total_size: bytes.len() as u64,
        ..Default::default()
    };
    h.client.upload_file(header, &bytes).await.unwrap();

    let app = h.root.join("apps/1");
    let run = |command: String| {
        let client = h.client.clone();
        async move {
            let mut stream = client
                .exec_task(ExecTaskRequest {
                    command,
                    ..Default::default()
                })
                .await
                .unwrap();
            let mut last = None;
            while let Some(frame) = stream.next().await {
                last = Some(frame.unwrap());
            }
            last.unwrap().exit_code
        }
    };
    assert_eq!(run(format!("mkdir -p {}", app.display())).await, 0);
    assert_eq!(
        run(format!("tar -xf {} -C {}", remote.display(), app.display())).await,
        0
    );
    assert!(app.join("Dockerfile").exists());
    assert_eq!(run(format!("rm -f {}", remote.display())).await, 0);
    assert!(!remote.exists());
    assert_eq!(run(format!("rm -rf {}", app.display())).await, 0);
    assert!(!app.exists());
}

async fn next_states(states: &mut agent_proto::Streaming<ContainerStatesResponse>) -> ContainerStatesResponse {
    let wait = tokio::time::timeout(std::time::Duration::from_secs(10), states.message());
    wait.await.expect("no snapshot").unwrap().unwrap()
}

#[tokio::test]
async fn container_states_are_watched_and_resent_only_when_they_change() {
    let bin = tempfile::tempdir().unwrap();
    let listing = bin.path().join("listing");
    let line = |state: &str| format!(r#"{{"ID":"aa11","Names":"web","State":"{state}","Status":""}}"#);
    std::fs::write(&listing, line("running")).unwrap();
    let docker = bin.path().join("docker");
    let script = format!("#!/bin/sh\nexec /bin/cat {}\n", listing.display());
    std::fs::write(&docker, script).unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = bin.path().to_path_buf();
    let h = start_host_with(false, |policy| policy.bin_dirs = vec![path]).await;

    let mut states = h.client.watch_container_states().await.unwrap();
    assert_eq!(next_states(&mut states).await.containers[0].state, "running");
    let unchanged = tokio::time::timeout(std::time::Duration::from_secs(3), states.message()).await;
    assert!(unchanged.is_err(), "an unchanged listing was sent again");

    std::fs::write(&listing, line("exited")).unwrap();
    assert_eq!(next_states(&mut states).await.containers[0].state, "exited");
}

#[tokio::test]
async fn the_first_process_table_does_not_wait_for_a_cpu_reading() {
    let h = start_host(false).await;

    let first = h.client.list_processes().await.unwrap();
    assert!(first.cpu_pending);
    assert!(!first.processes.is_empty());
    // Too soon to measure against, and it must not push out the only reading there is.
    assert!(h.client.list_processes().await.unwrap().cpu_pending);

    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert!(!h.client.list_processes().await.unwrap().cpu_pending);
}
