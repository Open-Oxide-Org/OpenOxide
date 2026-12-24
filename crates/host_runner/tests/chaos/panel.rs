use crate::docker::{snapshot, viewer};
use crate::fake_docker::{FakeDocker, Fault, Route};
use crate::harness::*;
use agent_grpc::v1::*;
use sha2::Digest;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p1_stalled_stats_readers() {
    scenario(async {
        let _fake = FakeDocker::start(150);
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut streams = Vec::new();
        for _ in 0..10 {
            let mut client = daemon.client().await;
            let request = StreamStatsRequest {
                stream: true,
                ..Default::default()
            };
            let mut stream = client.stream_container_stats(request).await.unwrap().into_inner();
            stream.message().await.unwrap();
            streams.push((stream, client));
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
        let early = daemon.vitals().rss_kb;
        tokio::time::sleep(Duration::from_secs(40)).await;
        let late = daemon.vitals().rss_kb;
        note(
            "P1",
            format!(
                "rss with stalled readers: {early} -> {late} kB (baseline {})",
                daemon.base.rss_kb
            ),
        );
        assert!(late <= early + 8 * 1024, "[P1] backlog grows");
        drop(streams);
        probe.finish("P1");
        daemon.quiesce("P1").await;
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p2_stalled_exec_reader() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let mut client = daemon.client().await;
        let stream = client.exec_task(exec("docker run flood 500", 5)).await.unwrap();
        tokio::time::sleep(Duration::from_secs(8)).await;
        let children = children_of(daemon.pid);
        note(
            "P2",
            format!(
                "8 s after a 5 s timeout with an unread stream: children={children:?} threads={}",
                daemon.vitals().threads
            ),
        );
        probe.finish("P2");
        assert!(
            children.is_empty(),
            "[P2] B3: the command outlives its timeout while the client does not read"
        );
        drop(stream);
        daemon.quiesce("P2").await;
    });
}

pub fn children_of(pid: u32) -> Vec<String> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| {
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let (name, rest) = stat.rsplit_once(") ")?;
            let parent: u32 = rest.split(' ').nth(1)?.parse().ok()?;
            (parent == pid && !rest.starts_with('Z')).then(|| name.to_string())
        })
        .collect()
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p3_mixed_load() {
    scenario(async {
        let fake = FakeDocker::start(20);
        let mut daemon = Daemon::start(Options::default()).await;
        let mut latency = true;
        for hung in [false, true] {
            if hung {
                for route in [Route::List, Route::Inspect, Route::OneShot, Route::Stats] {
                    fake.fault(route, Fault::Hang);
                }
                std::fs::write("/tmp/work/ps.hang", "").unwrap();
            }
            let errors = Arc::new(AtomicUsize::new(0));
            let slowest = Arc::new(std::sync::Mutex::new((Duration::ZERO, Duration::ZERO)));
            let probe = Probe::start(&daemon).await;
            let mut load = tokio::task::JoinSet::new();
            for i in 0..100 {
                let mut client = daemon.client().await;
                let (errors, slowest) = (errors.clone(), slowest.clone());
                load.spawn(async move {
                    let failed = |ok: bool| {
                        if !ok {
                            errors.fetch_add(1, Ordering::SeqCst);
                        }
                    };
                    match i % 10 {
                        0..4 => {
                            let started = Instant::now();
                            failed(client.get_server_metrics(GetMetricsRequest::default()).await.is_ok());
                            let mut s = slowest.lock().unwrap();
                            s.0 = s.0.max(started.elapsed());
                        }
                        4..6 => failed(history(&mut client).await.is_ok()),
                        6 => failed(snapshot(&mut client).await.is_ok()),
                        7 => failed(client.stream_server_metrics(GetMetricsRequest::default()).await.is_ok()),
                        8 => failed(client.watch_container_states(WatchRequest::default()).await.is_ok()),
                        _ => failed(run(&mut client, exec("docker ps", 20)).await.is_ok()),
                    }
                });
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            let mut client = daemon.client().await;
            let started = Instant::now();
            history(&mut client).await.unwrap();
            let history_took = started.elapsed();
            let started = Instant::now();
            upload(&mut client, "/var/lib/openoxide/mixed", &vec![7; 1 << 20])
                .await
                .unwrap();
            let upload_took = started.elapsed();
            while load.join_next().await.is_some() {}
            note(
                "P3",
                format!(
                    "hung={hung} errors={} slowest GetServerMetrics={:?} history={history_took:?} upload={upload_took:?}",
                    errors.load(Ordering::SeqCst),
                    slowest.lock().unwrap().0
                ),
            );
            latency &= probe.report("P3");
            daemon.healthy("P3");
            if hung {
                assert!(
                    history_took < Duration::from_secs(2) && upload_took < Duration::from_secs(2),
                    "[P3] B21: history/upload queue behind Docker"
                );
            } else {
                assert_eq!(errors.load(Ordering::SeqCst), 0);
                assert!(slowest.lock().unwrap().0 < Duration::from_secs(5));
            }
        }
        fake.clear();
        let _ = std::fs::remove_file("/tmp/work/ps.hang");
        daemon.quiesce("P3").await;
        assert!(latency, "[P3] latency gate");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p4_abrupt_drops() {
    scenario(async {
        let fake = FakeDocker::start(20);
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        for round in 0..20 {
            // Each round has a runtime of its own; dropping it closes the sockets mid-stream.
            let marks: Vec<_> = (0..3).map(|i| format!("p4-{round}-{i}")).collect();
            let names = marks.clone();
            tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let mut client = connect(Some(TOKEN)).await.unwrap();
                    let mut held = Vec::new();
                    for name in &names {
                        held.push(
                            client
                                .exec_task(exec(&format!("docker run mark {name}"), 600))
                                .await
                                .unwrap(),
                        );
                    }
                    let _stats = viewer(client.clone(), Arc::default());
                    let _metrics = client
                        .stream_server_metrics(GetMetricsRequest::default())
                        .await
                        .unwrap();
                    let _watch = client.watch_container_states(WatchRequest::default()).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(300)).await;
                });
                runtime.shutdown_timeout(Duration::from_millis(100));
            })
            .await
            .unwrap();
        }
        probe.finish("P4");
        daemon.quiesce("P4").await;
        let survivors = std::fs::read_dir("/tmp/work/pids")
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path()).ok()?.trim().parse().ok())
            .filter(|pid| process_exists(*pid))
            .count();
        note("P4", format!("surviving exec children: {survivors}"));
        assert_eq!(survivors, 0);
        assert!(
            wait_until(Duration::from_secs(10), || fake.open() == 0).await,
            "[P4] docker connections left: {}",
            fake.open()
        );
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p5_connection_abuse() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            for _ in 0..20 {
                drop(tokio::net::TcpStream::connect(ADDR).await);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        probe.finish("P5a");
        daemon.quiesce("P5a").await;
        drop(daemon);

        let mut daemon = Daemon::start(Options {
            prlimit: vec!["--nofile=256".into()],
            ..Default::default()
        })
        .await;
        let mut held_client = daemon.client().await;
        held_client.get_agent_info(AgentInfoRequest::default()).await.unwrap();
        let mut idle = Vec::new();
        for _ in 0..400 {
            if let Ok(Ok(s)) =
                tokio::time::timeout(Duration::from_millis(200), tokio::net::TcpStream::connect(ADDR)).await
            {
                idle.push(s);
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        let before = daemon.vitals().ticks;
        tokio::time::sleep(Duration::from_secs(10)).await;
        let percent = (daemon.vitals().ticks - before) as f64 / 10.0;
        let works = tokio::time::timeout(
            Duration::from_secs(2),
            held_client.get_agent_info(AgentInfoRequest::default()),
        )
        .await;
        note(
            "P5b",
            format!(
                "fds exhausted: CPU {percent}% fds={} existing connection ok={}",
                daemon.vitals().fds,
                matches!(works, Ok(Ok(_)))
            ),
        );
        drop(idle);
        let again = tokio::time::timeout(Duration::from_secs(5), async {
            daemon.client().await.get_agent_info(AgentInfoRequest::default()).await
        })
        .await;
        assert!(matches!(again, Ok(Ok(_))), "[P5b] no new connections after release");
        daemon.healthy("P5b");
        assert!(percent < 50.0, "[P5b] B22: accept loop spins at {percent}%");
    });
}

pub async fn upload(
    client: &mut agent_grpc::client::Client,
    destination: &str,
    data: &[u8],
) -> Result<FileUploadResult, tonic::Status> {
    let messages = upload_messages(
        destination,
        data,
        data.len() as u64,
        hex::encode(sha2::Sha256::digest(data)),
    );
    client
        .upload_file(tokio_stream::iter(messages))
        .await
        .map(tonic::Response::into_inner)
}

pub fn upload_messages(destination: &str, data: &[u8], declared: u64, checksum: String) -> Vec<FileUploadMessage> {
    let header = file_upload_message::Message::Header(FileUploadHeader {
        destination: destination.into(),
        total_size: declared,
        checksum_sha256: checksum,
        ..Default::default()
    });
    std::iter::once(header)
        .chain(
            data.chunks(64 * 1024)
                .map(|c| file_upload_message::Message::Data(c.to_vec())),
        )
        .map(|message| FileUploadMessage { message: Some(message) })
        .collect()
}

pub fn parts() -> Vec<String> {
    std::fs::read_dir(DATA)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".part"))
        .collect()
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p6_uploads() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let mut client = daemon.client().await;
        let data = vec![9u8; 5 << 20];
        let target = format!("{DATA}/upload.bin");
        std::fs::write(&target, "original").unwrap();
        for _ in 0..50 {
            let half = upload_messages(&target, &data[..data.len() / 2], data.len() as u64, String::new());
            let (tx, rx) = tokio::sync::mpsc::channel(4);
            let mut client = daemon.client().await;
            let call = tokio::spawn(async move {
                client
                    .upload_file(tokio_stream::wrappers::ReceiverStream::new(rx))
                    .await
            });
            for message in half {
                if tx.send(message).await.is_err() {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
            // Cancels the RPC: the server drops its handler future.
            call.abort();
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        let left = parts();
        note("P6", format!("after 50 dropped uploads: {} .part files", left.len()));
        let code = |r: Result<tonic::Response<FileUploadResult>, tonic::Status>| {
            r.map(|_| tonic::Code::Ok).unwrap_or_else(|e| e.code())
        };
        let too_big = upload_messages(&target, b"x", 300 << 20, String::new());
        let short = upload_messages(&target, b"x", 10, String::new());
        let wrong = upload_messages(&target, b"x", 1, "00".repeat(32));
        let codes = [
            code(client.upload_file(tokio_stream::iter(too_big)).await),
            code(client.upload_file(tokio_stream::iter(short)).await),
            code(client.upload_file(tokio_stream::iter(wrong)).await),
        ];
        note("P6", format!("oversize/short/bad checksum: {codes:?}"));
        assert_eq!(
            codes,
            [
                tonic::Code::ResourceExhausted,
                tonic::Code::DataLoss,
                tonic::Code::DataLoss
            ]
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
        daemon.healthy("P6");
        assert!(left.is_empty(), "[P6] B9: {} temporary files left behind", left.len());
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p7_auth() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let long = "x".repeat(64 * 1024);
        for token in [
            None,
            Some("wrong"),
            Some(""),
            Some(long.as_str()),
            Some("CANARY-TOK-7f3"),
        ] {
            let mut client = connect(token).await.unwrap();
            let results = [
                client
                    .get_agent_info(AgentInfoRequest::default())
                    .await
                    .err()
                    .map(|e| e.code()),
                client
                    .exec_task(exec("docker run mark auth", 5))
                    .await
                    .err()
                    .map(|e| e.code()),
                client
                    .db_studio(DbStudioRequest::default())
                    .await
                    .err()
                    .map(|e| e.code()),
                history(&mut client).await.err().map(|e| e.code()),
                client
                    .upload_file(tokio_stream::iter(upload_messages(
                        "/var/lib/openoxide/a",
                        b"x",
                        1,
                        String::new(),
                    )))
                    .await
                    .err()
                    .map(|e| e.code()),
            ];
            for code in results {
                assert!(
                    matches!(
                        code,
                        Some(tonic::Code::Unauthenticated)
                            | Some(tonic::Code::Internal)
                            | Some(tonic::Code::ResourceExhausted)
                    ),
                    "[P7] token {:?} gave {code:?}",
                    token.map(str::len)
                );
            }
        }
        assert!(
            !std::path::Path::new("/tmp/work/pids/auth").exists(),
            "[P7] ran before authenticating"
        );
        assert!(!std::path::Path::new("/var/lib/openoxide/a").exists());
        note("P7", "every RPC refused before side effects");
        daemon.healthy("P7");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p8_listen_rules() {
    scenario(async {
        let log = std::path::PathBuf::from("/tmp/out/p8.log");
        let exits = |env: Vec<(&str, &str)>| {
            let options = Options {
                env: env.into_iter().map(|(a, b)| (a.into(), b.into())).collect(),
                ..Default::default()
            };
            let mut child = Daemon::command(&options, &log).spawn().unwrap();
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(2) {
                if let Some(status) = child.try_wait().unwrap() {
                    return Some(status.success());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
            None
        };
        let open = exits(vec![
            ("OPENOXIDE_GRPC_LISTEN", "0.0.0.0:50999"),
            ("OPENOXIDE_TOKEN", ""),
        ]);
        let token = exits(vec![("OPENOXIDE_GRPC_LISTEN", "0.0.0.0:50999")]);
        let partial = exits(vec![("OPENOXIDE_TLS_CERT", "/nonexistent")]);
        note(
            "P8",
            format!("open-without-token={open:?} with-token={token:?} partial-tls={partial:?}"),
        );
        assert_eq!((open, token, partial), (Some(false), None, Some(false)));
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p9_oversize_messages() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let mut client = daemon.client().await;
        let huge = "a".repeat(5 << 20);
        let status = client.exec_task(exec(&huge, 5)).await.unwrap_err();
        note("P9", format!("5 MB command: {:?}", status.code()));
        client
            .get_agent_info(AgentInfoRequest::default())
            .await
            .expect("connection unusable");
        let before = daemon.vitals().rss_kb;
        let big = "i".repeat(3_900_000);
        for i in 0..200 {
            let request = ExecTaskRequest {
                command_id: format!("{i}{big}"),
                ..exec("test -e /", 5)
            };
            let _ = run(&mut client, request).await;
        }
        let after = daemon.vitals();
        note(
            "P9",
            format!(
                "200 x 3.9 MB command ids: rss {before} -> {} hwm {} kB",
                after.rss_kb, after.hwm_kb
            ),
        );
        assert!(
            after.rss_kb < before + 16 * 1024,
            "[P9] command ids are stored unbounded"
        );
        daemon.healthy("P9");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p10_tunnel_storm() {
    scenario(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:50998").await.unwrap();
        let dials = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = dials.clone();
        let panel = tokio::spawn(async move {
            let mut n = 0;
            while let Ok((mut stream, _)) = listener.accept().await {
                seen.lock().unwrap().push(Instant::now());
                n += 1;
                let kind = n % 4;
                tokio::spawn(async move {
                    let mut buf = [0u8; 512];
                    let _ = stream.read(&mut buf).await;
                    match kind {
                        1 => {}
                        2 => tokio::time::sleep(Duration::from_secs(30)).await,
                        3 => {
                            let _ = stream.write_all(&vec![b'x'; 1 << 20]).await;
                        }
                        _ => {
                            let _ = stream.write_all(b"OK\n").await;
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    }
                });
            }
        });
        let env = vec![("OPENOXIDE_TUNNEL_URL".into(), "127.0.0.1:50998".into())];
        let mut daemon = Daemon::start(Options {
            env,
            ..Default::default()
        })
        .await;
        let probe = Probe::start(&daemon).await;
        tokio::time::sleep(Duration::from_secs(90)).await;
        let times = dials.lock().unwrap().clone();
        let gaps: Vec<_> = times.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect();
        note("P10", format!("{} dials in 90 s, gaps {gaps:?} s", times.len()));
        probe.finish("P10");
        daemon.healthy("P10");
        assert!(daemon.vitals().fds <= daemon.base.fds + 3);
        let (took, status) = daemon.terminate();
        note("P10", format!("SIGTERM with tunnel: {took:?} {status:?}"));
        assert!(status.is_some_and(|s| s.success()) && took < Duration::from_secs(5));
        panel.abort();
    });
}
