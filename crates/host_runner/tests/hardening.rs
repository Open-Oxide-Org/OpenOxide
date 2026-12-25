//! Regressions from the chaos runs: stuck peers, held pipes, damaged files and hostile sizes.
//! Every Docker socket and program here is a fake; nothing reaches the real host.
mod common;

use agent_grpc::v1::*;
use common::{policy, start_host_with};
use host_runner::capabilities::exec::{self, ExecError, ExecRequest, Policy};
use host_runner::capabilities::http::{self, HttpError, HttpRequest};
use host_runner::capabilities::toolbox::Toolbox;
use host_runner::db_metrics::{Database, Poller, discovery, stats};
use host_runner::db_studio::{self, DbEngine, DbTarget, Limits, StudioQueryRequest};
use host_runner::metrics_recorder;
use host_runner::metrics_store::MetricsStore;
use host_runner::pty::{Pty, PtyEvent};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// A policy whose only Docker socket is `socket` and whose only programs are in `bin`.
fn fake_policy(root: &Path, socket: &Path) -> Policy {
    Policy {
        unix_sockets: vec![socket.to_path_buf()],
        bin_dirs: vec![root.join("bin")],
        ..policy(root)
    }
}

fn program(root: &Path, name: &str, script: &str) {
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let path = root.join("bin").join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn command(program: &str, args: &[&str], stdin: Option<Vec<u8>>) -> ExecRequest {
    ExecRequest {
        program: program.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        stdin,
        timeout_ms: None,
        cwd: None,
        stream: false,
    }
}

/// An Engine that answers each request with `answer(request line)`, written verbatim.
fn engine(socket: &Path, answer: impl Fn(&str, &mut UnixStream) + Send + Sync + 'static) {
    let listener = UnixListener::bind(socket).unwrap();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let answer = answer.clone();
            std::thread::spawn(move || {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf) {
                        Ok(n) if n > 0 => raw.extend_from_slice(&buf[..n]),
                        _ => return,
                    }
                }
                let line = String::from_utf8_lossy(&raw).lines().next().unwrap().to_string();
                answer(&line, &mut stream);
            });
        }
    });
}

fn json_reply(stream: &mut UnixStream, status: u16, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

#[test]
fn connecting_to_a_docker_that_stopped_accepting_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _queued = UnixStream::connect(&socket).unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let policy = fake_policy(dir.path(), &socket);
    let request = HttpRequest {
        socket: Some(socket.display().to_string()),
        host: None,
        method: "GET".into(),
        path: "/containers/json".into(),
        headers: Default::default(),
        body: None,
        timeout_ms: None,
    };
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_millis(300);
        let result = http::request_body(&policy, &request, deadline, &|| false);
        done.send(matches!(result, Err(HttpError::Timeout))).unwrap();
    });
    assert_eq!(finished.recv_timeout(Duration::from_secs(3)), Ok(true));
}

#[test]
fn a_descendant_that_left_the_group_cannot_hold_a_command_open() {
    let dir = tempfile::tempdir().unwrap();
    program(dir.path(), "docker", "setsid sleep 8 &\nexit 0");
    let policy = fake_policy(dir.path(), &dir.path().join("none.sock"));
    let started = Instant::now();
    let result = exec::run(
        &policy,
        &command("docker", &["ps"], None),
        Duration::from_millis(500),
        1024,
    );
    assert!(matches!(result, Err(ExecError::Timeout)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_caller_that_stops_reading_does_not_keep_the_command_past_its_time() {
    let fake = tempfile::tempdir().unwrap();
    let pid_file = fake.path().join("pid");
    program(
        fake.path(),
        "docker",
        &format!("echo $$ > {}\nexec head -c 500000000 /dev/zero", pid_file.display()),
    );
    let bin = fake.path().join("bin");
    let mut host = start_host_with(false, |policy| {
        policy.bin_dirs = vec![bin, "/usr/bin".into(), "/bin".into()];
        policy.unix_sockets = Vec::new();
    })
    .await;
    let request = ExecTaskRequest {
        command: "docker ps".into(),
        timeout_seconds: 1,
        ..Default::default()
    };
    let unread = host.client.exec_task(request).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "the command is still running"
    );
    drop(unread);
}

#[tokio::test]
async fn binary_stdin_arrives_unchanged() {
    let mut host = start_host_with(false, |policy| policy.unix_sockets = Vec::new()).await;
    let data: Vec<u8> = (0..300_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let target = host.root.join("blob");
    let request = ExecTaskRequest {
        command: format!("dd of={} status=none", target.display()),
        stdin: data.clone(),
        ..Default::default()
    };
    let mut stream = host.client.exec_task(request).await.unwrap().into_inner();
    while stream.message().await.unwrap().is_some() {}
    assert_eq!(std::fs::read(target).unwrap(), data);
}

#[test]
fn an_upload_cut_off_by_a_stop_leaves_no_temporary_file() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (host, _sender) = runtime.block_on(async {
        let mut host = start_host_with(false, |_| {}).await;
        let header = file_upload_message::Message::Header(FileUploadHeader {
            destination: host.root.join("big.bin").display().to_string(),
            total_size: 1 << 20,
            ..Default::default()
        });
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        for message in [header, file_upload_message::Message::Data(vec![1; 1024])] {
            sender.send(FileUploadMessage { message: Some(message) }).await.unwrap();
        }
        let mut client = host.client.clone();
        tokio::spawn(async move {
            let _ = client
                .upload_file(tokio_stream::wrappers::ReceiverStream::new(receiver))
                .await;
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        host.client.get_agent_info(AgentInfoRequest::default()).await.unwrap();
        (host, sender)
    });
    assert_eq!(
        std::fs::read_dir(&host.root).unwrap().count(),
        1,
        "the upload is in flight"
    );
    drop(runtime);
    assert_eq!(std::fs::read_dir(&host.root).unwrap().count(), 0);
}

#[tokio::test]
async fn a_container_list_over_one_megabyte_is_still_read() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    let label = "l".repeat(8 * 1024);
    engine(&socket, move |_, stream| {
        let list: Vec<String> = (0..200)
            .map(|i| format!(r#"{{"Id":"c{i}","Names":["/a{i}"],"Labels":{{"a":"{label}"}}}}"#))
            .collect();
        json_reply(stream, 200, &format!("[{}]", list.join(",")));
    });
    let mut host = start_host_with(false, |policy| policy.unix_sockets = vec![socket.clone()]).await;
    let reply = host
        .client
        .get_server_metrics(GetMetricsRequest::default())
        .await
        .unwrap();
    assert_eq!(reply.into_inner().metrics[0].containers_running, Some(200));
}

fn toolbox_policy(root: &Path, socket: &Path) -> Policy {
    Policy {
        toolbox: Some(Toolbox::default()),
        ..fake_policy(root, socket)
    }
}

/// A running toolbox whose exec start is answered with `attach`.
fn toolbox_engine(socket: &Path, attach: &'static [u8], running: bool, inspections: Arc<AtomicUsize>) {
    engine(socket, move |line, stream| {
        if line.starts_with("POST /exec/e1/start") {
            let _ = stream.write_all(attach);
        } else if line.starts_with("GET /exec/") {
            inspections.fetch_add(1, Ordering::SeqCst);
            json_reply(stream, 200, &format!(r#"{{"Running":{running},"ExitCode":0,"Pid":0}}"#));
        } else if line.contains("/exec ") {
            json_reply(stream, 201, r#"{"Id":"e1"}"#);
        } else {
            json_reply(stream, 200, r#"{"State":{"Running":true}}"#);
        }
    });
}

#[test]
fn a_cut_exec_stream_is_an_error_and_not_a_clean_exit() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    toolbox_engine(
        &socket,
        b"HTTP/1.1 101 UPGRADED\r\n\r\n\x01\0\0\0",
        false,
        Arc::default(),
    );
    let policy = toolbox_policy(dir.path(), &socket);
    let result = exec::run(&policy, &command("docker", &["ps"], None), Duration::from_secs(3), 1024);
    assert!(
        matches!(&result, Err(ExecError::Spawn(m)) if m.contains("mid-frame")),
        "{result:?}"
    );
}

#[test]
fn a_lingering_exec_is_not_polled_without_pause() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    let inspections = Arc::new(AtomicUsize::new(0));
    toolbox_engine(&socket, b"HTTP/1.1 101 UPGRADED\r\n\r\n", true, inspections.clone());
    let policy = toolbox_policy(dir.path(), &socket);
    let result = exec::run(&policy, &command("docker", &["ps"], None), Duration::from_secs(2), 1024);
    assert!(matches!(result, Err(ExecError::Timeout)), "{result:?}");
    assert!(inspections.load(Ordering::SeqCst) < 30, "{inspections:?}");
}

#[test]
fn an_endless_pull_progress_line_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    engine(&socket, |line, stream| {
        if line.contains("/images/create") {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let block = [b'a'; 64 * 1024];
            for _ in 0..64 {
                if stream.write_all(&block).is_err() {
                    return;
                }
            }
        } else {
            json_reply(stream, 404, "{}");
        }
    });
    let policy = toolbox_policy(dir.path(), &socket);
    let result = exec::run(&policy, &command("docker", &["ps"], None), Duration::from_secs(5), 1024);
    assert!(
        matches!(&result, Err(ExecError::Spawn(m)) if m.contains("line too long")),
        "{result:?}"
    );
}

fn history_point(at: i64) -> ServerHistoryPoint {
    ServerHistoryPoint {
        timestamp: at,
        ..Default::default()
    }
}

#[test]
fn damage_that_only_a_write_reaches_starts_a_new_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metrics.sqlite");
    let containers = |at: i64| {
        (0..20)
            .map(|i| {
                (
                    format!("c-{i}"),
                    ContainerHistoryPoint {
                        timestamp: at,
                        ..Default::default()
                    },
                )
            })
            .collect::<Vec<_>>()
    };
    {
        let store = MetricsStore::open(&path).unwrap();
        for i in 1..200 {
            store.record(&history_point(i * 60), &containers(i * 60)).unwrap();
        }
    }
    let mut file = std::fs::File::options().write(true).open(&path).unwrap();
    let pages = file.metadata().unwrap().len() / 4096;
    // Every page after the schema's.
    file.seek(std::io::SeekFrom::Start(4096)).unwrap();
    for _ in 1..pages {
        file.write_all(&[0xa5; 4096]).unwrap();
    }
    drop(file);
    let store = MetricsStore::open(&path).unwrap();
    store.record(&history_point(100_000), &containers(100_000)).unwrap();
    let history = store.history(MetricsRange::Hour, false, 100_000).unwrap();
    assert_eq!(history.server_points.len(), 1);
}

#[test]
fn a_store_that_cannot_open_yet_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metrics.sqlite");
    std::fs::create_dir(&path).unwrap();
    let history = Arc::new(OnceLock::new());
    let quiet = fake_policy(dir.path(), &dir.path().join("none.sock"));
    let root = PathBuf::from("/");
    metrics_recorder::keep(path.clone(), quiet, root, history.clone(), Duration::from_millis(50)).unwrap();
    assert!(history.get().is_none());
    std::fs::remove_dir(&path).unwrap();
    let started = Instant::now();
    while history.get().is_none() && started.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(history.get().is_some());
}

#[tokio::test]
async fn a_shell_that_exits_takes_its_session_and_does_not_wait_for_escapees() {
    // fd 3 keeps the terminal open in jobs whose own stdin the shell redirects.
    let script = "exec 3<&0; sleep 20 <&3 >/dev/null 2>&1 & echo job=$!; setsid sleep 6 <&3 & exit 3";
    let (pty, mut events) = Pty::spawn("/bin/sh", &["-c".into(), script.into()], 80, 24).unwrap();
    let mut seen = Vec::new();
    let code = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(event) = events.recv().await {
            match event {
                PtyEvent::Output(data) => seen.extend(data),
                PtyEvent::Exit(code) => return code,
            }
        }
        -1
    })
    .await
    .expect("an escaped process held the shell open");
    assert_eq!(code, 3);
    let text = String::from_utf8_lossy(&seen);
    let job = text.split("job=").nth(1).unwrap().split_whitespace().next().unwrap();
    // Swept before the shell was reaped, so a later `kill` has no pid left to signal.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let state = std::fs::read_to_string(format!("/proc/{job}/stat")).unwrap_or_default();
    assert!(
        state.is_empty() || state.contains(") Z "),
        "background job survived: {state}"
    );
    pty.kill();
}

#[tokio::test]
async fn a_program_started_beside_a_terminal_inherits_neither_end() {
    let (_pty, _events) = Pty::spawn("/bin/sh", &[], 80, 24).unwrap();
    let out = std::process::Command::new("ls")
        .args(["-l", "/proc/self/fd"])
        .output()
        .unwrap();
    let listing = String::from_utf8_lossy(&out.stdout);
    assert!(!listing.contains("ptmx") && !listing.contains("/dev/pts"), "{listing}");
}

fn target(engine: DbEngine, port: u16, password: &str) -> DbTarget {
    DbTarget {
        engine,
        host: "127.0.0.1".into(),
        port,
        database: None,
        user: None,
        password: Some(password.into()),
    }
}

#[tokio::test]
async fn new_credentials_are_tried_at_once_after_a_refused_login() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let logins = Arc::new(AtomicUsize::new(0));
    let seen = logins.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n @ 1..) = stream.read(&mut buf).await {
                    // One refusal per command in the packet.
                    let commands = buf[..n].iter().filter(|b| **b == b'*').count();
                    let reply = "-WRONGPASS invalid password\r\n".repeat(commands);
                    if stream.write_all(reply.as_bytes()).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    let database = |password| Database {
        name: "db".into(),
        target: target(DbEngine::Redis, port, password),
        reachable: true,
    };
    let mut poller = Poller::default();
    poller.poll(vec![database("old")], 0).await;
    poller.poll(vec![database("old")], 60).await;
    assert_eq!(logins.load(Ordering::SeqCst), 1);
    // A pass that missed the container does not forget the refusal either.
    poller.poll(Vec::new(), 120).await;
    poller.poll(vec![database("old")], 180).await;
    assert_eq!(logins.load(Ordering::SeqCst), 1);
    poller.poll(vec![database("new")], 240).await;
    assert_eq!(logins.load(Ordering::SeqCst), 2);
}

#[test]
fn hung_inspections_do_not_hide_the_other_databases() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    engine(&socket, |line, stream| {
        if ["/c0/", "/c1/", "/c2/"].iter().any(|id| line.contains(id)) {
            std::thread::sleep(Duration::from_secs(10));
        } else if line.contains("/containers/") {
            json_reply(
                stream,
                200,
                r#"{"Id":"x","Config":{"Image":"redis:8"},"NetworkSettings":{"Networks":{"openoxide":{"IPAddress":"127.0.0.1"}}}}"#,
            );
        } else {
            json_reply(stream, 404, "{}");
        }
    });
    let listed: Vec<wasm_monitor::docker_stats::Container> = (0..6)
        .map(|i| serde_json::from_str(&format!(r#"{{"Id":"c{i}","Names":["/openoxide-svc-{i}"]}}"#)).unwrap())
        .collect();
    let policy = fake_policy(dir.path(), &socket);
    let deadline = Instant::now() + Duration::from_secs(5);
    let found = discovery::discover(&policy, socket.to_str().unwrap(), &listed, deadline);
    assert_eq!(found.len(), 3);
}

#[tokio::test]
async fn a_timed_out_postgres_connection_is_closed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        assert!(stream.read(&mut buf).await.unwrap() > 0);
        // Logged in, then silent.
        stream.write_all(b"R\0\0\0\x08\0\0\0\0Z\0\0\0\x05I").await.unwrap();
        while stream.read(&mut buf).await.is_ok_and(|n| n > 0) {}
    });
    let query = StudioQueryRequest {
        query: "SELECT 1".into(),
        read_only: false,
        limit: None,
        timeout_secs: Some(1),
    };
    assert!(
        db_studio::query(&target(DbEngine::Postgres, port, "p"), &query)
            .await
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("the connection was never closed")
        .unwrap();
}

#[test]
fn a_very_wide_document_becomes_a_table_quickly() {
    let mut document = mongodb::bson::Document::new();
    for i in 0..50_000 {
        document.insert(format!("k{i}"), 1);
    }
    let started = Instant::now();
    let output = db_studio::mongo::table(vec![document], Limits::new(None, None));
    assert_eq!(output.columns.len(), 50_000);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn counters_at_the_limit_do_not_overflow() {
    let max = u64::MAX;
    let reading = stats::mongo(&serde_json::json!({
        "opcounters": {"insert": max, "query": max, "update": max, "delete": max, "getmore": max, "command": max},
        "connections": {"current": max, "available": max},
    }));
    assert_eq!((reading.ops, reading.connection_limit), (Some(max), Some(max)));
}

#[tokio::test]
async fn failing_accepts_are_spaced_out() {
    use tokio_stream::StreamExt;
    let failures = tokio_stream::iter((0..3).map(|_| Err::<(), _>(std::io::Error::other("out of descriptors"))));
    let started = tokio::time::Instant::now();
    let seen: Vec<_> = host_runner::listen::paced(failures).collect().await;
    assert_eq!(seen.len(), 3);
    assert!(started.elapsed() >= Duration::from_millis(300));
}

#[tokio::test]
async fn callers_at_the_same_moment_share_one_container_listing() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("d.sock");
    let listings = Arc::new(AtomicUsize::new(0));
    let seen = listings.clone();
    engine(&socket, move |_, stream| {
        seen.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(500));
        json_reply(stream, 200, "[]");
    });
    let host = start_host_with(false, |policy| policy.unix_sockets = vec![socket.clone()]).await;
    let mut calls = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let mut client = host.client.clone();
        calls.spawn(async move { client.get_server_metrics(GetMetricsRequest::default()).await });
    }
    while let Some(call) = calls.join_next().await {
        let reply = call.unwrap().unwrap().into_inner();
        assert_eq!(reply.metrics[0].containers_running, Some(0));
    }
    assert!(listings.load(Ordering::SeqCst) <= 3, "{listings:?}");
}
