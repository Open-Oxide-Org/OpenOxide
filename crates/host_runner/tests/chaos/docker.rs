use crate::fake_docker::{FakeDocker, Fault, Route, never_accept};
use crate::harness::*;
use agent_grpc::client::Client;
use agent_grpc::v1::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub async fn snapshot(client: &mut Client) -> Result<Vec<String>, tonic::Status> {
    let mut stream = client
        .stream_container_stats(StreamStatsRequest::default())
        .await?
        .into_inner();
    let mut lines = Vec::new();
    while let Some(frame) = stream.message().await? {
        lines.push(frame.json_line);
    }
    Ok(lines)
}

/// A live stats viewer that counts frames, reconnecting when its stream ends.
pub fn viewer(mut client: Client, frames: Arc<AtomicUsize>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let request = StreamStatsRequest {
                stream: true,
                ..Default::default()
            };
            if let Ok(stream) = client.stream_container_stats(request).await {
                let mut stream = stream.into_inner();
                while let Ok(Some(_)) = stream.message().await {
                    frames.fetch_add(1, Ordering::Relaxed);
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d1_docker_never_accepts() {
    scenario(async {
        let dead = never_accept();
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let started = Instant::now();
        let mut calls = tokio::task::JoinSet::new();
        for i in 0..50 {
            let mut client = daemon.client().await;
            calls.spawn(async move {
                if i < 40 {
                    let _ = client.get_server_metrics(GetMetricsRequest::default()).await;
                } else {
                    let _ = snapshot(&mut client).await;
                }
            });
        }
        let ended = tokio::time::timeout(Duration::from_secs(60), async {
            while calls.join_next().await.is_some() {}
        })
        .await;
        note(
            "D1",
            format!("50 calls ended={} after {:?}", ended.is_ok(), started.elapsed()),
        );
        let mut client = daemon.client().await;
        let history = tokio::time::timeout(Duration::from_secs(1), history(&mut client)).await;
        assert!(
            ended.is_ok() && started.elapsed() < Duration::from_secs(30),
            "[D1] calls stuck"
        );
        assert!(history.is_ok(), "[D1] history blocked behind Docker calls");
        probe.finish("D1");
        drop(dead);
        let _fake = FakeDocker::start(3);
        let lines = tokio::time::timeout(Duration::from_secs(15), snapshot(&mut client)).await;
        assert_eq!(lines.expect("[D1] stats did not resume").expect("[D1] stats").len(), 3);
        daemon.quiesce("D1").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d2_docker_accepts_and_is_silent() {
    scenario(async {
        let fake = FakeDocker::start(20);
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut client = daemon.client().await;
        fake.state
            .hung
            .lock()
            .unwrap()
            .extend((0..5).map(|i| format!("c{i:05}")));
        let started = Instant::now();
        let lines = snapshot(&mut client).await;
        note(
            "D2",
            format!(
                "snapshot {:?} lines in {:?}",
                lines.as_ref().map(Vec::len),
                started.elapsed()
            ),
        );
        assert_eq!(lines.unwrap().len(), 15);
        assert!(started.elapsed() < Duration::from_secs(21));
        fake.clear();
        fake.fault(Route::List, Fault::Hang);
        let started = Instant::now();
        assert!(snapshot(&mut client).await.is_err());
        assert!(started.elapsed() < Duration::from_secs(21));
        fake.clear();
        probe.finish("D2");
        daemon.quiesce("D2").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d3_docker_drips() {
    scenario(async {
        let fake = FakeDocker::start(20);
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut client = daemon.client().await;
        fake.fault(Route::List, Fault::Drip(Duration::from_secs(10)));
        let started = Instant::now();
        assert!(snapshot(&mut client).await.is_err());
        note("D3", format!("dripping list ended in {:?}", started.elapsed()));
        assert!(started.elapsed() < Duration::from_secs(10));
        fake.clear();
        fake.fault(Route::Stats, Fault::Drip(Duration::from_millis(1)));
        let view = viewer(daemon.client().await, Arc::default());
        tokio::time::sleep(Duration::from_secs(5)).await;
        let before = daemon.vitals().ticks;
        tokio::time::sleep(Duration::from_secs(10)).await;
        let percent = (daemon.vitals().ticks - before) as f64 / 10.0;
        note(
            "D3",
            format!("CPU with 20 dripping stats streams: {percent}% of a core"),
        );
        view.abort();
        fake.clear();
        probe.finish("D3");
        daemon.quiesce("D3").await;
        assert!(percent < 50.0, "[D3] dripping streams pin the CPU");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d4_docker_bombs() {
    scenario(async {
        const BOMB: usize = 100 << 20;
        for (route, toolbox) in [
            (Route::List, false),
            (Route::Inspect, false),
            (Route::Stats, false),
            (Route::Events, false),
            (Route::Pull, true),
            (Route::ExecStart, true),
        ] {
            let fake = FakeDocker::start(2);
            let env = if toolbox {
                vec![("OPENOXIDE_TOOLBOX_CONTAINER".into(), "chaos-tb".into())]
            } else {
                Vec::new()
            };
            let mut daemon = Daemon::start(Options {
                env,
                ..Default::default()
            })
            .await;
            let mut client = daemon.client().await;
            fake.fault(route, Fault::Bomb(BOMB));
            if route == Route::Pull {
                // Creation answers 404 so that the image is pulled.
                fake.fault(Route::Inspect, Fault::Cut(0));
            }
            let before = daemon.vitals().rss_kb;
            let outcome = if route == Route::Pull {
                fake.clear();
                drop(fake);
                let missing = missing_toolbox(BOMB);
                let out = run(&mut client, exec("docker ps", 15)).await;
                missing.abort();
                format!("{out:?}")
            } else if toolbox {
                format!("{:?}", run(&mut client, exec("docker ps", 15)).await)
            } else if matches!(route, Route::Stats | Route::Events) {
                let view = viewer(daemon.client().await, Arc::default());
                tokio::time::sleep(Duration::from_secs(8)).await;
                view.abort();
                "viewed".to_string()
            } else {
                format!(
                    "{:?}",
                    tokio::time::timeout(Duration::from_secs(25), snapshot(&mut client))
                        .await
                        .map(|r| r.map(|l| l.len()))
                )
            };
            let v = daemon.vitals();
            let short: String = outcome.chars().take(200).collect();
            note("D4", format!("{route:?}: rss {before} -> hwm {} kB; {short}", v.hwm_kb));
            assert!(
                v.hwm_kb < before + 40 * 1024,
                "[D4] {route:?} reply is buffered without a limit ({} kB)",
                v.hwm_kb
            );
            daemon.healthy("D4");
        }
    });
}

/// An Engine whose toolbox does not exist and whose image pull is one endless line.
fn missing_toolbox(bytes: usize) -> tokio::task::JoinHandle<()> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = std::fs::remove_file(SOCKET);
    let listener = tokio::net::UnixListener::bind(SOCKET).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                if text.contains("/images/create") {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").await;
                    let block = vec![b'a'; 64 * 1024];
                    let mut sent = 0;
                    while sent < bytes && stream.write_all(&block).await.is_ok() {
                        sent += block.len();
                    }
                } else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\n\r\n{}")
                        .await;
                }
            });
        }
    })
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d5_docker_cuts_replies() {
    scenario(async {
        let fake = FakeDocker::start(3);
        let mut daemon = Daemon::start(Options::default()).await;
        let mut client = daemon.client().await;
        for cut in [0, 5, 17, 40, 60] {
            fake.fault(Route::List, Fault::Cut(cut));
            assert!(
                snapshot(&mut client).await.is_err(),
                "[D5] list cut at {cut} read as success"
            );
        }
        drop(daemon);
        fake.clear();

        let env = vec![("OPENOXIDE_TOOLBOX_CONTAINER".into(), "chaos-tb".into())];
        daemon = Daemon::start(Options {
            env,
            ..Default::default()
        })
        .await;
        client = daemon.client().await;
        // Inside the 8-byte frame header, and inside its payload.
        for extra in [4, 9] {
            let head = "HTTP/1.1 101 UPGRADED\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n".len();
            fake.fault(Route::ExecStart, Fault::Cut(head + extra));
            let (out, _, exit, error) = run(&mut client, exec("docker ps", 5)).await.unwrap();
            note(
                "D5",
                format!(
                    "exec frame cut at +{extra}: out={} exit={exit} error={error:?}",
                    out.len()
                ),
            );
            assert!(
                !error.is_empty() || exit != 0,
                "[D5] a cut exec frame became a clean exit"
            );
        }
        fake.clear();
        daemon.quiesce("D5").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d5b_exec_inspect_stuck_running() {
    scenario(async {
        let fake = FakeDocker::start(1);
        let env = vec![("OPENOXIDE_TOOLBOX_CONTAINER".into(), "chaos-tb".into())];
        let mut daemon = Daemon::start(Options {
            env,
            ..Default::default()
        })
        .await;
        let mut client = daemon.client().await;
        // The stream ends but Docker keeps reporting the exec as running.
        drop(fake);
        let running = running_exec();
        let counter = running.1.clone();
        let out = run(&mut client, exec("docker ps", 3)).await.unwrap();
        let rate = counter.load(Ordering::SeqCst) as f64 / 3.0;
        note(
            "D5b",
            format!("exit={} error={:?} inspect connections/s={rate:.0}", out.2, out.3),
        );
        running.0.abort();
        daemon.healthy("D5b");
        assert!(rate < 25.0, "[D5b] exit status polled {rate:.0} times a second");
    });
}

fn running_exec() -> (tokio::task::JoinHandle<()>, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = std::fs::remove_file(SOCKET);
    let listener = tokio::net::UnixListener::bind(SOCKET).unwrap();
    let inspections = Arc::new(AtomicUsize::new(0));
    let count = inspections.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let count = count.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                let (status, body) = if text.starts_with("POST /exec/e1/start") {
                    let _ = stream.write_all(b"HTTP/1.1 101 UPGRADED\r\n\r\n").await;
                    return;
                } else if text.starts_with("GET /exec/") {
                    count.fetch_add(1, Ordering::SeqCst);
                    ("200 OK", r#"{"Running":true,"Pid":0}"#)
                } else if text.contains("/exec ") {
                    ("201 Created", r#"{"Id":"e1"}"#)
                } else {
                    ("200 OK", r#"{"State":{"Running":true}}"#)
                };
                let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (task, inspections)
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d6_dockerd_restarts() {
    scenario(async {
        let mut fake = FakeDocker::start(10);
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let frames = Arc::new(AtomicUsize::new(0));
        let views: Vec<_> = {
            let mut views = Vec::new();
            for _ in 0..5 {
                views.push(viewer(daemon.client().await, frames.clone()));
            }
            views
        };
        for gap in [1, 15, 70] {
            tokio::time::sleep(Duration::from_secs(3)).await;
            fake.stop();
            tokio::time::sleep(Duration::from_secs(gap)).await;
            fake.listen();
            let before = frames.load(Ordering::Relaxed);
            let resumed = wait_until(Duration::from_secs(15), || frames.load(Ordering::Relaxed) > before + 20).await;
            note("D6", format!("gap {gap}s: streams resumed={resumed}"));
            assert!(resumed, "[D6] stats did not resume after a {gap} s gap");
        }
        let db = rusqlite::Connection::open(format!("{DATA}/metrics.sqlite")).unwrap();
        let zeros: i64 = db
            .query_row(
                "SELECT count(*) FROM server_samples WHERE tier = 60 AND containers_running = 0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let rows: i64 = db
            .query_row("SELECT count(*) FROM server_samples WHERE tier = 60", [], |r| r.get(0))
            .unwrap();
        note(
            "D6",
            format!("B17: {zeros} of {rows} stored minutes claim 0 containers"),
        );
        views.iter().for_each(|v| v.abort());
        probe.finish("D6");
        daemon.quiesce("D6").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d7_two_hundred_labelled_containers() {
    scenario(async {
        let fake = FakeDocker::start(200);
        fake.state.label_bytes.store(8 * 1024, Ordering::SeqCst);
        let mut daemon = Daemon::start(Options::default()).await;
        let mut client = daemon.client().await;
        let lines = snapshot(&mut client).await;
        note(
            "D7",
            format!("200 containers x 8 KB labels: {:?}", lines.as_ref().map(Vec::len)),
        );
        assert_eq!(lines.expect("[D7] listing failed").len(), 200);
        daemon.quiesce("D7").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d8_container_shells_against_a_hung_docker() {
    scenario(async {
        // A shell's Engine calls: create, start (hijacked) and, afterwards, inspect.
        let shells = shell_engine();
        let mut daemon = Daemon::start(Options::default()).await;
        let mut open = Vec::new();
        for _ in 0..20 {
            let mut client = daemon.client().await;
            let (tx, rx) = tokio::sync::mpsc::channel(4);
            tx.send(ShellMessage {
                payload: Some(shell_message::Payload::Open(ShellOpen {
                    container: "app".into(),
                    shell: "sh".into(),
                    cols: 80,
                    rows: 24,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
            let stream = client.shell(tokio_stream::wrappers::ReceiverStream::new(rx)).await;
            open.push((
                stream.map(|s| s.into_inner()).map_err(|e| e.message().to_string()),
                tx,
                client,
            ));
        }
        let opened = open.iter().filter(|s| s.0.is_ok()).count();
        note(
            "D8",
            format!("opened {opened} shells: {:?}", open.first().map(|s| s.0.as_ref().err())),
        );
        shells.1.store(1, Ordering::SeqCst);
        drop(open);
        let started = Instant::now();
        let settled = wait_until(Duration::from_secs(30), || {
            let v = daemon.vitals();
            v.fds <= daemon.base.fds + 2
        })
        .await;
        let v = daemon.vitals();
        note(
            "D8",
            format!(
                "fds {} (baseline {}), settled={settled} in {:?}",
                v.fds,
                daemon.base.fds,
                started.elapsed()
            ),
        );
        shells.0.abort();
        daemon.healthy("D8");
        assert!(opened == 20 && settled, "[D8] B25: cleanup of closed shells never ends");
    });
}

/// Serves interactive execs; once the flag is set every other call hangs.
pub fn shell_engine() -> (tokio::task::JoinHandle<()>, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _ = std::fs::remove_file(SOCKET);
    let listener = tokio::net::UnixListener::bind(SOCKET).unwrap();
    let hang = Arc::new(AtomicUsize::new(0));
    let flag = hang.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let flag = flag.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&raw).into_owned();
                if flag.load(Ordering::SeqCst) == 1 {
                    std::future::pending::<()>().await;
                }
                if text.contains("/start ") && text.contains("/exec/") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 101 UPGRADED\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n$ ")
                        .await;
                    while matches!(stream.read(&mut buf).await, Ok(n) if n > 0) {}
                    return;
                }
                let (status, body) = if text.contains("/exec ") {
                    ("201 Created", r#"{"Id":"e1"}"#)
                } else {
                    (
                        "200 OK",
                        r#"{"Running":true,"ExitCode":0,"Pid":0,"State":{"Running":true}}"#,
                    )
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    (task, hang)
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn d9_container_churn() {
    scenario(async {
        let fake = FakeDocker::start(150);
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut views = Vec::new();
        for _ in 0..5 {
            views.push(viewer(daemon.client().await, Arc::default()));
        }
        let started = Instant::now();
        let mut next = 150;
        while started.elapsed() < Duration::from_secs(60) {
            {
                let mut containers = fake.state.containers.lock().unwrap();
                containers.drain(..30);
                containers.extend((next..next + 30).map(|i| (format!("c{i:05}"), format!("app-{i}"))));
                next += 30;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        note("D9", format!("open docker connections under churn: {}", fake.open()));
        views.iter().for_each(|v| v.abort());
        probe.finish("D9");
        daemon.quiesce("D9").await;
    });
}
