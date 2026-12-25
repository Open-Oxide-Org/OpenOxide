use app::jobs::{PruneServerMetrics, RollUpMetrics};
use app::models::{AgentStatus, ContainerMetric, Resolution, Server, ServerMetric, User};
use app::services::agent::grpc::parse_stats_line;
use app::services::agent::history::ContainerRecorder;
use app::services::agent::session::store_metrics;
use app::services::agent::types::{ContainerStat, Metrics};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use wasm_monitor::docker_stats::ContainerHealth;

async fn server_of(owner: &User) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: "metered",
        host: "203.0.113.20",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    Ok(server)
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).unwrap()
}

/// The end of the newest interval of `resolution` that finished at least one interval ago.
fn finished_interval(resolution: Resolution) -> i64 {
    let period = resolution.period_secs() as i64;
    (now() / period - 1) * period
}

async fn sample(
    server: &Server,
    resolution: Resolution,
    second: i64,
    cpu: f64,
    net_rx: i64,
) -> laravel::Result<ServerMetric> {
    create!(ServerMetric {
        server_id: server.id,
        resolution: resolution,
        cpu_percent: cpu,
        cpu_max: cpu,
        mem_used: (cpu * 10.0) as i64,
        mem_used_max: (cpu * 10.0) as i64,
        mem_total: 8_000,
        disk_used: 1,
        disk_total: 2,
        load1: 1.0,
        net_rx: net_rx,
        net_rx_rate: cpu,
        recorded_at: at(second),
    })
    .await
}

async fn container_sample(server: &Server, resolution: Resolution, second: i64, cpu: f64) -> laravel::Result<()> {
    create!(ContainerMetric {
        server_id: server.id,
        service_id: None::<u64>,
        name: "web",
        resolution: resolution,
        cpu: cpu,
        cpu_max: cpu,
        mem_used: cpu as i64,
        mem_max: cpu as i64,
        mem_limit: 100,
        net_rx_rate: cpu,
        net_tx_rate: 0.0,
        block_read_rate: 0.0,
        block_write_rate: 0.0,
        recorded_at: at(second),
    })
    .await?;
    Ok(())
}

async fn server_rows(server: &Server, resolution: Resolution) -> laravel::Result<Vec<ServerMetric>> {
    Ok(ServerMetric::query()
        .filter(ServerMetric::server_id.eq(server.id) & ServerMetric::resolution.eq(resolution))
        .get()
        .await?
        .into_iter()
        .collect())
}

async fn container_rows(server: &Server, resolution: Resolution) -> laravel::Result<Vec<ContainerMetric>> {
    Ok(ContainerMetric::query()
        .filter(ContainerMetric::server_id.eq(server.id) & ContainerMetric::resolution.eq(resolution))
        .order_by(ContainerMetric::recorded_at.asc())
        .get()
        .await?
        .into_iter()
        .collect())
}

#[laravel::test]
async fn roll_ups_average_keep_peaks_and_the_last_counter_once(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    let end = finished_interval(Resolution::TenMinutes);
    for minute in 1..=10 {
        let second = end - 600 + minute * 60;
        sample(
            &server,
            Resolution::OneMinute,
            second,
            minute as f64 * 10.0,
            minute * 100,
        )
        .await?;
        container_sample(&server, Resolution::OneMinute, second, minute as f64).await?;
    }

    app.job(RollUpMetrics).await.assert_succeeded();
    app.job(RollUpMetrics).await.assert_succeeded();

    let rows = server_rows(&server, Resolution::TenMinutes).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].recorded_at, at(end));
    assert_eq!((rows[0].cpu_percent, rows[0].cpu_max), (55.0, 100.0));
    assert_eq!((rows[0].mem_used, rows[0].mem_used_max), (550, 1000));
    assert_eq!((rows[0].net_rx, rows[0].net_rx_rate), (1000, 55.0));

    let containers = container_rows(&server, Resolution::TenMinutes).await?;
    assert_eq!(containers.len(), 1);
    assert_eq!((containers[0].cpu, containers[0].cpu_max), (5.5, 10.0));
    assert_eq!((containers[0].mem_max, containers[0].net_rx_rate), (10, 5.5));
    Ok(())
}

#[laravel::test]
async fn an_interval_with_too_few_rows_is_not_averaged(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    let end = finished_interval(Resolution::TenMinutes);
    for minute in 1..=8 {
        sample(&server, Resolution::OneMinute, end - 600 + minute * 60, 1.0, 0).await?;
    }
    let twenty = finished_interval(Resolution::TwentyMinutes) - 1200;
    for half in 1..=2 {
        sample(&server, Resolution::TenMinutes, twenty - 1200 + half * 600, 4.0, 0).await?;
    }

    app.job(RollUpMetrics).await.assert_succeeded();

    assert_eq!(server_rows(&server, Resolution::TenMinutes).await?.len(), 2);
    assert_eq!(server_rows(&server, Resolution::TwentyMinutes).await?.len(), 1);
    Ok(())
}

#[laravel::test]
async fn pruning_keeps_each_tier_for_its_own_retention(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    for tier in Resolution::ALL {
        let retention = tier.retention_secs() as i64;
        assert!(retention <= 7 * 86_400);
        for age in [retention - 300, retention + 300] {
            sample(&server, tier, now() - age, 1.0, 0).await?;
            container_sample(&server, tier, now() - age, 1.0).await?;
        }
    }

    app.job(PruneServerMetrics).await.assert_succeeded();

    for tier in Resolution::ALL {
        let cutoff = at(now() - tier.retention_secs() as i64 - 60);
        let server_rows = server_rows(&server, tier).await?;
        let container_rows = container_rows(&server, tier).await?;
        assert!(!server_rows.is_empty() && server_rows.iter().all(|row| row.recorded_at > cutoff));
        assert!(!container_rows.is_empty() && container_rows.iter().all(|row| row.recorded_at > cutoff));
    }
    Ok(())
}

#[laravel::test]
async fn rolled_rows_never_pose_as_the_latest_sample(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    sample(&server, Resolution::OneMinute, now() - 60, 12.5, 0).await?;
    sample(&server, Resolution::TenMinutes, now(), 90.0, 0).await?;

    app.get("/servers")
        .acting_as(&owner)
        .await
        .assert_inertia()
        // Opening the page registers the local host, which lists first.
        .equals("servers.1.name", "metered")
        .equals("servers.1.cpu_percent", 12.5);
    app.get(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .has_count("history", 1)
        .equals("history.0.cpu_percent", 12.5);
    app.get(format!("/servers/{}/agent", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("history.0.cpu_percent", 12.5)
        .assert_json_path("metrics.cpu_percent", 12.5);
    Ok(())
}

#[laravel::test]
async fn history_follows_the_requested_range(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = server_of(&owner).await?;
    for (tier, age, cpu) in [
        (Resolution::OneMinute, 60, 1.0),
        (Resolution::TenMinutes, 6 * 3600, 2.0),
        (Resolution::TwentyMinutes, 18 * 3600, 3.0),
        (Resolution::TwoHours, 5 * 86_400, 4.0),
    ] {
        sample(&server, tier, now() - age, cpu, 0).await?;
        container_sample(&server, tier, now() - age, cpu).await?;
    }

    for (range, cpu) in [("1h", 1.0), ("12h", 2.0), ("24h", 3.0), ("7d", 4.0)] {
        app.get(format!("/servers/{}?range={range}", server.id))
            .acting_as(&owner)
            .await
            .assert_inertia()
            .equals("range", range)
            .has_count("history", 1)
            .equals("history.0.cpu_percent", cpu);
        app.get(format!("/servers/{}/container-metrics?range={range}", server.id))
            .acting_as(&owner)
            .await
            .assert_ok()
            .assert_json_path("containers.0.name", "web")
            .assert_json_path("containers.0.samples.0.cpu", cpu);
    }

    app.get(format!("/servers/{}/container-metrics", server.id))
        .acting_as(&other)
        .await
        .assert_forbidden();
    Ok(())
}

fn usage(net_rx: &str, block_write: &str) -> ContainerStat {
    let line = format!(
        r#"{{"Name":"openoxide-svc-7","CPUPerc":"2.50%","MemUsage":"100B / 200B","NetIO":"{net_rx} / 0B","BlockIO":"0B / {block_write}","Health":"healthy","RestartCount":2}}"#
    );
    parse_stats_line(&line).unwrap()
}

#[laravel::test]
async fn one_container_row_a_minute_turns_counters_into_rates(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    let start = now() - 600;
    let mut recorder = ContainerRecorder::default();
    for (second, net_rx, written) in [
        (0, "1kB", "1kB"),
        (30, "4kB", "2kB"),
        (60, "7kB", "4kB"),
        (120, "1kB", "5kB"),
    ] {
        recorder
            .record(server.id, &[usage(net_rx, written)], at(start + second))
            .await?;
    }

    let rows = container_rows(&server, Resolution::OneMinute).await?;
    let rates: Vec<_> = rows.iter().map(|row| (row.net_rx_rate, row.block_write_rate)).collect();
    assert_eq!(rates, [(0.0, 0.0), (100.0, 50.0), (0.0, 1000.0 / 60.0)]);
    assert_eq!(rows[0].service_id, Some(7));
    assert_eq!((rows[0].mem_used, rows[0].mem_limit), (100, 200));

    let stat = usage("1kB", "1kB");
    assert_eq!(
        (stat.health, stat.restart_count),
        (Some(ContainerHealth::Healthy), Some(2))
    );
    Ok(())
}

#[laravel::test]
async fn server_rows_carry_network_rates(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    sample(&server, Resolution::OneMinute, now() - 100, 1.0, 1_000).await?;
    let metrics = Metrics {
        cpu_percent: 5.0,
        mem_used: 1,
        mem_total: 2,
        disk_used: 1,
        disk_total: 2,
        load1: 0.0,
        uptime_seconds: 1,
        net_rx: 11_000,
        net_tx: 0,
        containers_running: 3,
    };

    let row = store_metrics(server.id, &metrics).await?;

    assert!((98.0..=100.0).contains(&row.net_rx_rate), "{}", row.net_rx_rate);
    assert_eq!((row.net_tx_rate, row.containers_running), (0.0, 3));

    // Rows sampled over SSH carry no counters.
    sample(&server, Resolution::OneMinute, now() + 1, 1.0, 0).await?;
    assert_eq!(store_metrics(server.id, &metrics).await?.net_rx_rate, 0.0);
    Ok(())
}
