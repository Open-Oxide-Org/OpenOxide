use crate::harness::*;
use agent_grpc::v1::*;
use host_runner::metrics_store::MetricsStore;
use std::io::{BufRead, Seek, Write};
use std::path::Path;
use std::time::{Duration, Instant};

fn point(at: i64) -> ServerHistoryPoint {
    ServerHistoryPoint {
        timestamp: at,
        cpu_percent: 1.0,
        containers_running: 3,
        ..Default::default()
    }
}

fn containers(at: i64, n: usize, prefix: &str) -> Vec<(String, ContainerHistoryPoint)> {
    (0..n)
        .map(|i| {
            (
                format!("{prefix}-{i}"),
                ContainerHistoryPoint {
                    timestamp: at,
                    mem_used: 1,
                    ..Default::default()
                },
            )
        })
        .collect()
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn integrity(path: &Path) -> String {
    rusqlite::Connection::open(path)
        .and_then(|db| db.query_row("PRAGMA integrity_check", [], |r| r.get(0)))
        .unwrap_or_else(|e| e.to_string())
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn k1_busy_database() {
    scenario(async {
        let mut daemon = Daemon::start(Options::default()).await;
        let probe = Probe::start(&daemon).await;
        let db = rusqlite::Connection::open(format!("{DATA}/metrics.sqlite")).unwrap();
        db.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let mut readers = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let mut client = daemon.client().await;
            readers.spawn(async move { history(&mut client).await.map(drop) });
        }
        let finished = tokio::time::timeout(Duration::from_secs(8), async {
            while readers.join_next().await.is_some() {}
        })
        .await;
        db.execute_batch("COMMIT").unwrap();
        note(
            "K1",
            format!("10 readers during an exclusive lock finished={}", finished.is_ok()),
        );
        assert!(finished.is_ok());
        probe.finish("K1");
        daemon.quiesce("K1").await;
    });
}

/// Not a scenario: the process `k5_sigkill` kills. It prints each timestamp once it has committed.
#[test]
#[ignore = "chaos: child of k5"]
fn child_writer() {
    let Ok(path) = std::env::var("CHAOS_WRITER") else {
        return;
    };
    let store = MetricsStore::open(Path::new(&path)).unwrap();
    let mut at = std::env::var("CHAOS_FROM").unwrap().parse::<i64>().unwrap();
    let mut out = std::io::stdout();
    loop {
        store.record(&point(at), &containers(at, 20, "c")).unwrap();
        writeln!(out, "\n@{at}").unwrap();
        out.flush().unwrap();
        at += 1;
    }
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn k5_sigkill() {
    require();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("metrics.sqlite");
    let mut committed = Vec::new();
    let mut from = 1_000_000i64;
    for round in 0..200u64 {
        let mut child = std::process::Command::new("/tmp/tests/chaos")
            .args([
                "--exact",
                "disk::child_writer",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("CHAOS_WRITER", &path)
            .env("CHAOS_FROM", from.to_string())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let reader = std::thread::spawn(move || {
            out.lines()
                .map_while(Result::ok)
                .filter_map(|l| l.strip_prefix('@')?.parse::<i64>().ok())
                .collect::<Vec<_>>()
        });
        std::thread::sleep(Duration::from_millis(5 + (round * 37) % 195));
        child.kill().unwrap();
        child.wait().unwrap();
        committed.extend(reader.join().unwrap());
        assert_eq!(integrity(&path), "ok", "[K5] round {round}");
        from += 10_000;
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    // Rows expire by tier, so only those the one-minute tier still keeps are expected.
    let newest = *committed.last().unwrap();
    let missing = committed
        .iter()
        .filter(|at| **at > newest - 3 * 3600)
        .filter(|at| {
            db.query_row(
                "SELECT 1 FROM server_samples WHERE tier = 60 AND at = ?1",
                [**at],
                |_| Ok(()),
            )
            .is_err()
        })
        .count();
    let size = std::fs::metadata(&path).unwrap().len();
    note(
        "K5",
        format!(
            "{} commits over 200 kills, {missing} lost, file {size} bytes",
            committed.len()
        ),
    );
    assert_eq!(missing, 0);
}

type Damage = Box<dyn Fn(&Path)>;

fn seeded(path: &Path) {
    let store = MetricsStore::open(path).unwrap();
    let start = now() - 7 * 24 * 3600;
    for i in 0..2000 {
        let at = start + i * 300;
        store.record(&point(at), &containers(at, 10, "c")).unwrap();
    }
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn k4_corrupt_file() {
    scenario(async {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.sqlite");
        seeded(&original);
        rusqlite::Connection::open(&original)
            .unwrap()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
            .unwrap();
        let bytes = std::fs::read(&original).unwrap();
        let size = bytes.len() as u64;
        let pages = size / 4096;
        let mut cases: Vec<(String, Damage)> = Vec::new();
        for cut in [0, 100, 4096, size / 2, size - 1] {
            cases.push((
                format!("truncate to {cut}"),
                Box::new(move |p| {
                    std::fs::File::options()
                        .write(true)
                        .open(p)
                        .unwrap()
                        .set_len(cut)
                        .unwrap();
                }),
            ));
        }
        for offset in [20, 4096 + 100, (pages / 2) * 4096 + 100, (pages - 1) * 4096 + 100] {
            cases.push((
                format!("flip 64 bytes at {offset}"),
                Box::new(move |p| {
                    let mut file = std::fs::File::options().write(true).open(p).unwrap();
                    file.seek(std::io::SeekFrom::Start(offset)).unwrap();
                    file.write_all(&[0xa5; 64]).unwrap();
                }),
            ));
        }
        for page in [1, 2, 3, pages / 3, pages / 2, pages - 2, pages - 1] {
            cases.push((
                format!("overwrite page {page} of {pages}"),
                Box::new(move |p| {
                    let mut file = std::fs::File::options().write(true).open(p).unwrap();
                    file.seek(std::io::SeekFrom::Start(page * 4096)).unwrap();
                    file.write_all(&[0xa5; 4096]).unwrap();
                }),
            ));
        }
        cases.push((
            "replaced by a directory".into(),
            Box::new(|p| {
                std::fs::remove_file(p).unwrap();
                std::fs::create_dir(p).unwrap();
            }),
        ));
        let mut stuck = Vec::new();
        for (name, damage) in &cases {
            let path = directory.path().join("case").join("metrics.sqlite");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::copy(&original, &path).unwrap();
            damage(&path);
            // What the recorder does every minute: record, and keep going after an error.
            let result = MetricsStore::open(&path).and_then(|store| {
                let at = now();
                let _ = store.record(&point(at), &containers(at, 10, "c"));
                store.record(&point(at + 60), &containers(at + 60, 10, "c"))?;
                store
                    .history(MetricsRange::Week, true, at + 120)
                    .map(|h| h.server_points.len())
            });
            note("K4", format!("{name}: {result:?}"));
            if result.is_err() && *name != "replaced by a directory" {
                stuck.push(name.clone());
            }
        }
        assert!(
            stuck.is_empty(),
            "[K4] B11: the store never records again after: {stuck:?}"
        );
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn k3_bad_start() {
    scenario(async {
        wipe(DATA);
        // A directory where the file belongs stands in for a store that cannot open yet.
        std::fs::create_dir(format!("{DATA}/metrics.sqlite")).unwrap();
        let mut daemon = Daemon::start(Options {
            keep_data: true,
            ..Default::default()
        })
        .await;
        let mut client = daemon.client().await;
        let info = client
            .get_agent_info(AgentInfoRequest::default())
            .await
            .unwrap()
            .into_inner();
        assert!(!has_history(&info));
        std::fs::remove_dir(format!("{DATA}/metrics.sqlite")).unwrap();
        let started = Instant::now();
        let mut recovered = false;
        while !recovered && started.elapsed() < Duration::from_secs(125) {
            tokio::time::sleep(Duration::from_secs(2)).await;
            recovered = has_history(
                &client
                    .get_agent_info(AgentInfoRequest::default())
                    .await
                    .unwrap()
                    .into_inner(),
            );
        }
        note(
            "K3",
            format!("history recovered={recovered} after {:?}", started.elapsed()),
        );
        daemon.healthy("K3");
        assert!(recovered, "[K3] B12: history stays off until a restart");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn k6_full_history() {
    scenario(async {
        wipe(DATA);
        let path = format!("{DATA}/metrics.sqlite");
        {
            let store = MetricsStore::open(Path::new(&path)).unwrap();
            let end = now();
            // 7 days at 5-minute steps, then an hour of one-off names.
            for i in 0..2016 {
                let at = end - 7 * 24 * 3600 + i * 300;
                store.record(&point(at), &containers(at, 200, "svc")).unwrap();
            }
            for i in 0..60 {
                let at = end - 3600 + i * 60;
                store
                    .record(&point(at), &containers(at, 84, &format!("task-{i}")))
                    .unwrap();
            }
        }
        let mut daemon = Daemon::start(Options {
            keep_data: true,
            ..Default::default()
        })
        .await;
        let mut client = daemon.client().await;
        let mut failures = Vec::new();
        for range in [
            MetricsRange::Hour,
            MetricsRange::HalfDay,
            MetricsRange::Day,
            MetricsRange::Week,
        ] {
            let started = Instant::now();
            let request = GetMetricsHistoryRequest {
                range: range.into(),
                include_containers: true,
                include_databases: true,
            };
            let result = client.get_metrics_history(request).await;
            note(
                "K6",
                format!(
                    "{range:?}: {:?} in {:?}",
                    result
                        .as_ref()
                        .map(|r| r.get_ref().container_series.len())
                        .map_err(|e| e.code()),
                    started.elapsed()
                ),
            );
            if result.is_err() {
                failures.push(range);
            }
        }
        note("K6", format!("hwm {} kB", daemon.vitals().hwm_kb));
        assert!(failures.is_empty(), "[K6] history too large to receive: {failures:?}");
        daemon.healthy("K6");
    });
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn k2_disk_full() {
    scenario(async {
        let env = vec![("OPENOXIDE_DATA_DIR".into(), "/tmp/small".into())];
        wipe("/tmp/small");
        let mut daemon = Daemon::start(Options {
            env,
            ..Default::default()
        })
        .await;
        let path = Path::new("/tmp/small/metrics.sqlite");
        let store = MetricsStore::open(path).unwrap();
        let at = now() - 60;
        store.record(&point(at), &containers(at, 10, "c")).unwrap();
        let mut filler = std::fs::File::create("/tmp/small/filler").unwrap();
        while filler.write_all(&[1u8; 64 * 1024]).is_ok() {}
        while filler.write_all(&[1u8; 512]).is_ok() {}
        let failures = (1..6)
            .filter(|i| store.record(&point(at + i), &containers(at + i, 200, "d")).is_err())
            .count();
        drop(filler);
        let mut client = daemon.client().await;
        let readable = history(&mut client).await.map(|h| h.server_points.len());
        let upload = crate::panel::upload(&mut client, "/var/lib/openoxide/ok", b"x")
            .await
            .is_ok();
        std::fs::remove_file("/tmp/small/filler").unwrap();
        let after = store.record(&point(at + 10), &containers(at + 10, 10, "c"));
        note(
            "K2",
            format!(
                "{failures}/5 records failed while full, read={:?} elsewhere upload={upload} after={after:?} integrity={}",
                readable.map_err(|e| e.code()),
                integrity(path)
            ),
        );
        assert!(after.is_ok() && integrity(path) == "ok");
        daemon.healthy("K2");
    });
}
