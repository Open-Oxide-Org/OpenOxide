use crate::docker::{snapshot, viewer};
use crate::fake_docker::{FakeDocker, Fault, Route};
use crate::harness::*;
use agent_proto::AgentClient;
use agent_proto::rpc::*;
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
            let client = daemon.client().await;
            let request = StreamStatsRequest {
                stream: true,
                ..Default::default()
            };
            let mut stream = client.stream_container_stats(request).await.unwrap();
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
        let client = daemon.client().await;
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
                let client = daemon.client().await;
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
                            failed(client.get_server_metrics().await.is_ok());
                            let mut s = slowest.lock().unwrap();
                            s.0 = s.0.max(started.elapsed());
                        }
                        4..6 => failed(history(&client).await.is_ok()),
                        6 => failed(snapshot(&client).await.is_ok()),
                        7 => failed(client.stream_server_metrics().await.is_ok()),
                        8 => failed(client.watch_container_states().await.is_ok()),
                        _ => failed(run(&client, exec("docker ps", 20)).await.is_ok()),
                    }
                });
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            let client = daemon.client().await;
            let started = Instant::now();
            history(&client).await.unwrap();
            let history_took = started.elapsed();
            let started = Instant::now();
            upload(&client, "/var/lib/openoxide/mixed", &vec![7; 1 << 20])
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
            let linked = daemon.client().await;
            tokio::task::spawn_blocking(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let client = linked;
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
                    let _metrics = client.stream_server_metrics().await.unwrap();
                    let _watch = client.watch_container_states().await.unwrap();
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

pub async fn upload(
    client: &AgentClient,
    destination: &str,
    data: &[u8],
) -> Result<FileUploadResult, agent_proto::Status> {
    let header = FileUploadHeader {
        destination: destination.into(),
        total_size: data.len() as u64,
        checksum_sha256: hex::encode(sha2::Sha256::digest(data)),
    };
    client.upload_file(header, data).await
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
        let client = daemon.client().await;
        let data = vec![9u8; 5 << 20];
        let target = format!("{DATA}/upload.bin");
        std::fs::write(&target, "original").unwrap();
        for _ in 0..50 {
            let (mut send, recv) = raw_upload(&daemon, &target, &data[..data.len() / 2], data.len() as u64).await;
            tokio::time::sleep(Duration::from_millis(30)).await;
            // The panel gives the call up half way.
            let _ = send.reset(0u32.into());
            drop(recv);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        let left = parts();
        note("P6", format!("after 50 dropped uploads: {} .part files", left.len()));
        let code = async |declared: u64, checksum_sha256: String| {
            let header = FileUploadHeader {
                destination: target.clone(),
                total_size: declared,
                checksum_sha256,
            };
            let sent = client.upload_file(header, b"x").await;
            sent.err().map(|e| e.code())
        };
        let codes = [
            code(300 << 20, String::new()).await,
            code(10, String::new()).await,
            code(1, "00".repeat(32)).await,
        ];
        note("P6", format!("oversize/short/bad checksum: {codes:?}"));
        assert_eq!(
            codes,
            [
                Some(agent_proto::Code::ResourceExhausted),
                Some(agent_proto::Code::DataLoss),
                Some(agent_proto::Code::DataLoss)
            ]
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "original");
        daemon.healthy("P6");
        assert!(left.is_empty(), "[P6] B9: {} temporary files left behind", left.len());
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn p9_oversize_messages() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let client = daemon.client().await;
        let huge = "a".repeat(5 << 20);
        let status = client.exec_task(exec(&huge, 5)).await.unwrap_err();
        note("P9", format!("5 MB command: {:?}", status.code()));
        ping(&client).await.expect("connection unusable");
        let before = daemon.vitals().rss_kb;
        let big = "i".repeat(3_900_000);
        for i in 0..200 {
            let request = ExecTaskRequest {
                command_id: format!("{i}{big}"),
                ..exec("test -e /", 5)
            };
            let _ = run(&client, request).await;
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
