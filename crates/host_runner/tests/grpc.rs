use std::os::unix::fs::PermissionsExt;
mod common;
use agent_grpc::v1::*;
use common::*;
use host_runner::hash::sha256_hex;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

#[tokio::test]
async fn module_rpcs_are_refused_as_unsupported() {
    let mut h = start_host(false).await;
    let run = h.client.run_module(RunModuleRequest::default()).await.unwrap_err();
    let invoke = h.client.invoke(InvokeRequest::default()).await.unwrap_err();
    let sync = h.client.module_sync(ModuleSyncRequest::default()).await.unwrap_err();
    for status in [run, invoke, sync] {
        assert_eq!(status.code(), tonic::Code::Unimplemented, "{status}");
    }
}

#[tokio::test]
async fn exec_task_runs_allow_listed_commands() {
    let mut h = start_host(false).await;
    let collect = |mut s: tonic::Streaming<ExecTaskOutput>| async move {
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
            .unwrap()
            .into_inner(),
    )
    .await;
    let exit = frames.last().unwrap();
    assert_eq!(
        (exit.kind, exit.exit_code),
        (ExecTaskOutputKind::ExecTaskOutputExit as i32, 0)
    );

    let frames = collect(
        h.client
            .exec_task(ExecTaskRequest {
                command: "test -d /definitely/missing".into(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner(),
    )
    .await;
    assert_eq!(frames.last().unwrap().exit_code, 1);

    let dest = h.root.join("out.txt");
    let req = ExecTaskRequest {
        command: format!("tee {}", dest.display()),
        stdin: b"piped".to_vec(),
        ..Default::default()
    };
    let frames = collect(h.client.exec_task(req).await.unwrap().into_inner()).await;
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
    assert_eq!(err.code(), tonic::Code::PermissionDenied);
}

#[tokio::test]
async fn shell_pty_round_trip() {
    let mut h = start_host(true).await;
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let msg = |p| ShellMessage { payload: Some(p) };
    tx.send(msg(shell_message::Payload::Open(ShellOpen {
        shell: "sh".into(),
        cols: 100,
        rows: 30,
        host: true,
        ..Default::default()
    })))
    .await
    .unwrap();
    let mut out = h.client.shell(ReceiverStream::new(rx)).await.unwrap().into_inner();
    tx.send(msg(shell_message::Payload::Input(ShellInput {
        data: b"stty size; echo $((6*7))\n".to_vec(),
    })))
    .await
    .unwrap();

    let mut seen = String::new();
    while !(seen.contains("30 100") && seen.contains("\r\n42")) {
        let m = tokio::time::timeout(std::time::Duration::from_secs(10), out.next())
            .await
            .expect("pty output")
            .unwrap()
            .unwrap();
        if let Some(shell_message::Payload::Stdout(o)) = m.payload {
            seen.push_str(&String::from_utf8_lossy(&o.data));
        }
    }
    tx.send(msg(shell_message::Payload::Resize(ShellResize { cols: 80, rows: 24 })))
        .await
        .unwrap();
    tx.send(msg(shell_message::Payload::Input(ShellInput {
        data: b"stty size\nexit 3\n".to_vec(),
    })))
    .await
    .unwrap();
    let mut code = None;
    while let Some(m) = tokio::time::timeout(std::time::Duration::from_secs(10), out.next())
        .await
        .expect("exit")
    {
        match m.unwrap().payload {
            Some(shell_message::Payload::Stdout(o)) => seen.push_str(&String::from_utf8_lossy(&o.data)),
            Some(shell_message::Payload::Exit(e)) => {
                code = Some(e.exit_code);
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
    let mut h = start_host(false).await;
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    tx.send(ShellMessage {
        payload: Some(shell_message::Payload::Open(ShellOpen::default())),
    })
    .await
    .unwrap();
    let err = h.client.shell(ReceiverStream::new(rx)).await.unwrap_err();
    assert_eq!(err.code(), tonic::Code::PermissionDenied);
}

#[tokio::test]
async fn upload_file_is_atomic_verified_and_rooted() {
    let mut h = start_host(false).await;
    let data = b"payload".to_vec();
    let upload = |dest: String, sha: String, c: Vec<u8>| {
        let msgs = vec![
            FileUploadMessage {
                message: Some(file_upload_message::Message::Header(FileUploadHeader {
                    destination: dest,
                    total_size: c.len() as u64,
                    checksum_sha256: sha,
                    ..Default::default()
                })),
            },
            FileUploadMessage {
                message: Some(file_upload_message::Message::Data(c)),
            },
        ];
        tokio_stream::iter(msgs)
    };
    let dest = h.root.join("sub/file.bin");
    let res = h
        .client
        .upload_file(upload(dest.display().to_string(), sha256_hex(&data), data.clone()))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(res.bytes_written, 7);
    assert_eq!(std::fs::read(&dest).unwrap(), data);
    assert_eq!(std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o644);

    let bad = h
        .client
        .upload_file(upload(
            h.root.join("bad").display().to_string(),
            sha256_hex(b"x"),
            data.clone(),
        ))
        .await
        .unwrap_err();
    assert_eq!(bad.code(), tonic::Code::DataLoss);
    assert!(!h.root.join("bad").exists());
    let outside = h
        .client
        .upload_file(upload("/etc/evil".into(), String::new(), data))
        .await
        .unwrap_err();
    assert_eq!(outside.code(), tonic::Code::PermissionDenied);
}

#[tokio::test]
async fn server_metrics_come_from_the_native_sampler() {
    let mut h = start_host(false).await;
    let r = h
        .client
        .get_server_metrics(GetMetricsRequest::default())
        .await
        .unwrap()
        .into_inner();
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
    let mut host = start_host_with(false, |policy| {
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
        .unwrap()
        .into_inner();
    assert_stats(&response.message().await.unwrap().unwrap().json_line);
    assert!(response.message().await.unwrap().is_none());

    // A later snapshot compares with the earlier reading instead of waiting for a second one.
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    let started = std::time::Instant::now();
    let mut response = host
        .client
        .stream_container_stats(StreamStatsRequest::default())
        .await
        .unwrap()
        .into_inner();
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
    let (mut h, _bin) = host_with_slow_docker().await;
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
    let (mut h, _bin) = host_with_slow_docker().await;
    let marker = h.root.join("marker");
    let request = ExecTaskRequest {
        command: format!("docker build {}", marker.display()),
        command_id: "7:once".into(),
        ..Default::default()
    };

    let mut stream = h.client.exec_task(request.clone()).await.unwrap().into_inner();
    let again = h.client.exec_task(request).await.unwrap_err();
    while stream.next().await.is_some() {}

    assert_eq!(again.code(), tonic::Code::AlreadyExists);
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "ran\n");
}

#[tokio::test]
async fn an_uploaded_archive_unpacks_and_is_removed_over_exec_task() {
    let mut h = start_host(false).await;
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
    h.client
        .upload_file(tokio_stream::iter(vec![
            FileUploadMessage {
                message: Some(file_upload_message::Message::Header(FileUploadHeader {
                    destination: remote.display().to_string(),
                    total_size: bytes.len() as u64,
                    ..Default::default()
                })),
            },
            FileUploadMessage {
                message: Some(file_upload_message::Message::Data(bytes)),
            },
        ]))
        .await
        .unwrap();

    let app = h.root.join("apps/1");
    let run = |command: String| {
        let mut client = h.client.clone();
        async move {
            let mut stream = client
                .exec_task(ExecTaskRequest {
                    command,
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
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
