use crate::docker::viewer;
use crate::exec::Terminal;
use crate::fake_docker::{FakeDocker, Fault, Route};
use crate::harness::*;
use agent_grpc::v1::*;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn median(mut values: Vec<u64>) -> u64 {
    values.sort();
    values.get(values.len() / 2).copied().unwrap_or(0)
}

/// Theil-Sen slope in units per hour, from `(seconds, value)` samples.
fn slope(samples: &[(f64, f64)]) -> f64 {
    let step = (samples.len() / 200).max(1);
    let thin: Vec<_> = samples.iter().step_by(step).collect();
    let mut slopes = Vec::new();
    for (i, a) in thin.iter().enumerate() {
        for b in &thin[i + 1..] {
            if b.0 > a.0 {
                slopes.push((b.1 - a.1) / (b.0 - a.0));
            }
        }
    }
    slopes.sort_by(f64::total_cmp);
    slopes.get(slopes.len() / 2).copied().unwrap_or(0.0) * 3600.0
}

#[test]
#[ignore = "chaos: run through scripts/host-chaos.sh"]
fn soak() {
    scenario(async {
        let total = Duration::from_secs(
            std::env::var("CHAOS_SOAK_SECS")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(120),
        );
        // A fault every `period`, for a fifth of it.
        let period = (total / 6).clamp(Duration::from_secs(30), Duration::from_secs(300));
        let mut fake = FakeDocker::start(60);
        let mut daemon = Daemon::start(Options::default()).await;
        let mut background = Vec::new();
        for _ in 0..3 {
            background.push(viewer(daemon.client().await, Arc::default()));
        }
        for _ in 0..2 {
            let mut client = daemon.client().await;
            background.push(tokio::spawn(async move {
                loop {
                    if let Ok(stream) = client.stream_server_metrics(GetMetricsRequest::default()).await {
                        let mut stream = stream.into_inner();
                        while let Ok(Some(_)) = stream.message().await {}
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }));
        }
        let mut client = daemon.client().await;
        background.push(tokio::spawn(async move {
            loop {
                let _ = run(&mut client, exec("docker ps", 10)).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }));
        let mut client = daemon.client().await;
        background.push(tokio::spawn(async move {
            loop {
                let _ = history(&mut client).await;
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }));
        let shells = daemon.client().await;
        background.push(tokio::spawn(async move {
            loop {
                if let Ok(mut terminal) = Terminal::open(shells.clone()).await {
                    terminal.send(b"echo so\"\"ak\n").await;
                    terminal.read_until("soak").await;
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        }));
        let mut reconnect = daemon.client().await;
        background.push(tokio::spawn(async move {
            loop {
                let request = StreamStatsRequest {
                    stream: true,
                    ..Default::default()
                };
                // Read in this task, so that ending it ends the stream too.
                let _ = tokio::time::timeout(Duration::from_secs(20), async {
                    if let Ok(stream) = reconnect.stream_container_stats(request).await {
                        let mut stream = stream.into_inner();
                        while let Ok(Some(_)) = stream.message().await {}
                    }
                })
                .await;
            }
        }));

        let started = Instant::now();
        let (mut samples, mut next, mut faults) = (Vec::new(), 1000usize, 0u32);
        while started.elapsed() < total {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if started.elapsed().as_secs() % 60 < 2 {
                let mut containers = fake.state.containers.lock().unwrap();
                containers.drain(..3);
                containers.extend((next..next + 3).map(|i| (format!("c{i:05}"), format!("app-{}", i % 90))));
                next += 3;
            }
            let due = (started.elapsed().as_secs() / period.as_secs()) as u32;
            if due > faults {
                faults = due;
                match due % 3 {
                    0 => fake.fault(Route::List, Fault::Hang),
                    1 => fake.fault(Route::OneShot, Fault::Cut(20)),
                    _ => fake.stop(),
                }
                tokio::time::sleep(period / 5).await;
                fake.clear();
                if due % 3 == 2 {
                    fake.listen();
                }
            }
            assert!(daemon.alive(), "[soak] daemon died: {}", daemon.stderr());
            let v = daemon.vitals();
            samples.push((started.elapsed().as_secs_f64(), v));
        }
        let secs = total.as_secs_f64();
        let after_warmup: Vec<_> = samples.iter().filter(|s| s.0 > secs / 6.0).collect();
        let window = |from: f64, to: f64| {
            median(
                samples
                    .iter()
                    .filter(|s| s.0 >= secs * from && s.0 <= secs * to)
                    .map(|s| s.1.rss_kb)
                    .collect(),
            )
        };
        // For a 30 minute run: minutes 10-15 against the last five.
        let (middle, last) = (window(1.0 / 3.0, 0.5), window(5.0 / 6.0, 1.0));
        let series = |f: fn(&Vitals) -> f64| slope(&after_warmup.iter().map(|s| (s.0, f(&s.1))).collect::<Vec<_>>());
        note(
            "soak",
            format!(
                "{secs}s, {} samples, {faults} faults: median RSS {middle} -> {last} kB; slope rss {:.0} kB/h, fds {:.2}/h, threads {:.2}/h; hwm {} kB; max zombies {}",
                samples.len(),
                series(|v| v.rss_kb as f64),
                series(|v| v.fds as f64),
                series(|v| v.threads as f64),
                daemon.vitals().hwm_kb,
                samples.iter().map(|s| s.1.zombies).max().unwrap_or(0),
            ),
        );
        background.iter().for_each(|t| t.abort());
        for task in background {
            let _ = task.await;
        }
        daemon.quiesce("soak").await;
        assert!(last <= middle + 1024, "[soak] RSS grew from {middle} to {last} kB");
    });
}
