mod common;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::Arc;

use agent_grpc::v1::{
    AgentInfoRequest, ContainerHistoryPoint, DatabaseHistoryPoint, DbMetricsStatus, DbStudioEngine,
    GetMetricsHistoryRequest, MetricsRange, ServerHistoryPoint,
};
use agent_grpc::{AgentService, METRICS_HISTORY_CAPABILITY};
use host_runner::capabilities::exec::Policy;
use host_runner::metrics_recorder::Recorder;
use host_runner::metrics_store::{DatabaseSample, MetricsStore, Tier};
use host_runner::service::{HostConfig, HostService};
use tonic::{Code, Request};

const MINUTE: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// A multiple of every tier's period.
const START: i64 = 1_800_000_000 / (2 * HOUR) * (2 * HOUR);

fn open(directory: &Path) -> MetricsStore {
    MetricsStore::open(&directory.join("metrics.sqlite")).unwrap()
}

fn server(timestamp: i64, cpu: f64) -> ServerHistoryPoint {
    ServerHistoryPoint {
        timestamp,
        cpu_percent: cpu,
        cpu_max: cpu,
        mem_used: cpu as u64 * 10,
        mem_used_max: cpu as u64 * 10,
        mem_total: 8_000,
        net_rx: timestamp as u64,
        net_rx_rate: cpu,
        containers_running: 2,
        ..Default::default()
    }
}

fn container(name: &str, timestamp: i64, cpu: f64) -> (String, ContainerHistoryPoint) {
    let point = ContainerHistoryPoint {
        timestamp,
        cpu_percent: cpu,
        cpu_max: cpu,
        mem_max: cpu as u64,
        ..Default::default()
    };
    (name.to_string(), point)
}

#[test]
fn minutes_are_returned_as_recorded_and_grouped_by_container() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(directory.path());
    for minute in 1..=3 {
        let at = START + minute * MINUTE;
        store
            .record(
                &server(at, minute as f64),
                &[container("web", at, 1.5), container("db", at, 2.5)],
            )
            .unwrap();
    }

    // A reopened file keeps what was written.
    drop(store);
    let store = open(directory.path());
    let now = START + 3 * MINUTE;
    let history = store.history(MetricsRange::Hour, true, now).unwrap();
    assert_eq!(history.server_points.len(), 3);
    assert_eq!(history.server_points[2], server(now, 3.0));
    let names: Vec<_> = history
        .container_series
        .iter()
        .map(|series| (series.name.as_str(), series.points.len()))
        .collect();
    assert_eq!(names, [("db", 3), ("web", 3)]);

    let bare = store.history(MetricsRange::Hour, false, now).unwrap();
    assert!(bare.container_series.is_empty());
}

#[test]
fn finished_intervals_are_averaged_once_and_keep_their_peaks() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(directory.path());
    for minute in 1..=10 {
        let at = START + minute * MINUTE;
        let cpu = minute as f64 * 10.0;
        store.record(&server(at, cpu), &[container("web", at, cpu)]).unwrap();
    }
    let end = START + 10 * MINUTE;
    let unfinished = store.history(MetricsRange::HalfDay, true, end).unwrap();
    assert!(unfinished.server_points.is_empty());

    // The next minutes finish the interval but must not change it.
    for minute in 11..=12 {
        let at = START + minute * MINUTE;
        store.record(&server(at, 500.0), &[]).unwrap();
    }
    let rolled = store.history(MetricsRange::HalfDay, true, end + 2 * MINUTE).unwrap();
    assert_eq!(rolled.server_points.len(), 1);
    let point = &rolled.server_points[0];
    assert_eq!((point.timestamp, point.cpu_percent, point.cpu_max), (end, 55.0, 100.0));
    assert_eq!(
        (point.mem_used, point.mem_used_max, point.mem_total),
        (550, 1000, 8_000)
    );
    assert_eq!((point.net_rx, point.containers_running), (end as u64, 2));
    let point = &rolled.container_series[0].points[0];
    assert_eq!((point.timestamp, point.cpu_percent, point.mem_max), (end, 55.0, 100));
}

#[test]
fn eight_days_fill_every_range_and_nothing_older_than_seven_days_stays() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(directory.path());
    let now = START + 8 * DAY + MINUTE;
    for at in (START + MINUTE..=now).step_by(MINUTE as usize) {
        store.record(&server(at, 5.0), &[container("web", at, 5.0)]).unwrap();
    }

    for (range, tier, seconds, count) in [
        (MetricsRange::Hour, Tier::OneMinute, HOUR, 60),
        (MetricsRange::HalfDay, Tier::TenMinutes, 12 * HOUR, 72),
        (MetricsRange::Day, Tier::TwentyMinutes, DAY, 72),
        (MetricsRange::Week, Tier::TwoHours, 7 * DAY, 84),
    ] {
        let history = store.history(range, true, now).unwrap();
        let points = &history.server_points;
        assert_eq!(points.len(), count, "{range:?}");
        assert_eq!(history.container_series[0].points.len(), count, "{range:?}");
        assert!(
            points
                .iter()
                .all(|p| p.timestamp > now - seconds && p.cpu_percent == 5.0)
        );
        assert!(
            points
                .windows(2)
                .all(|p| p[1].timestamp - p[0].timestamp == tier.period())
        );
    }

    let db = rusqlite::Connection::open(directory.path().join("metrics.sqlite")).unwrap();
    for table in ["server_samples", "container_samples"] {
        let (rows, oldest): (i64, i64) = db
            .query_row(&format!("SELECT COUNT(*), MIN(at) FROM {table}"), [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(rows, 180 + 72 + 72 + 84, "{table}");
        assert!(oldest > now - 7 * DAY, "{table}");
    }
}

#[test]
fn a_restart_after_downtime_rolls_up_before_it_prunes() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(directory.path());
    for minute in 1..=10 {
        store.record(&server(START + minute * MINUTE, 7.0), &[]).unwrap();
    }
    let back = START + 6 * HOUR;
    store.record(&server(back, 1.0), &[]).unwrap();

    let points = store.history(MetricsRange::HalfDay, false, back).unwrap().server_points;
    assert_eq!(points.len(), 1);
    assert_eq!((points[0].timestamp, points[0].cpu_percent), (START + 10 * MINUTE, 7.0));
    assert_eq!(
        store
            .history(MetricsRange::Hour, false, back)
            .unwrap()
            .server_points
            .len(),
        1
    );
}

#[test]
fn an_unreadable_file_is_replaced() {
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("metrics.sqlite"), "not a database ".repeat(100)).unwrap();
    let store = open(directory.path());
    store.record(&server(START, 1.0), &[]).unwrap();
    assert_eq!(
        store
            .history(MetricsRange::Hour, false, START)
            .unwrap()
            .server_points
            .len(),
        1
    );
}

#[test]
fn the_database_keeps_a_small_page_cache() {
    let directory = tempfile::tempdir().unwrap();
    assert_eq!(open(directory.path()).cache_size().unwrap(), -256);
}

/// Answers a listing with one container, then readings whose counters grow each time.
fn docker(socket: &Path) {
    let listener = UnixListener::bind(socket).unwrap();
    std::thread::spawn(move || {
        let mut reading = 0u64;
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap() == 1 {
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            let body = if request.starts_with("GET /containers/json") {
                r#"[{"Id":"ab12","Names":["/web"]}]"#.to_string()
            } else {
                assert!(request.starts_with("GET /containers/ab12/stats?stream=false&one-shot=true"));
                reading += 1;
                format!(
                    r#"{{"cpu_stats":{{"cpu_usage":{{"total_usage":{}}},"online_cpus":2,"system_cpu_usage":{}}},"memory_stats":{{"usage":1000,"limit":2000}},"networks":{{"eth0":{{"rx_bytes":{},"tx_bytes":0}}}}}}"#,
                    100 * reading,
                    1000 * reading,
                    1_000_000 * reading
                )
            };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
}

#[test]
fn the_recorder_stores_usage_since_its_previous_reading() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("docker.sock");
    docker(&socket);
    let store = Arc::new(open(directory.path()));
    let policy = Policy {
        unix_sockets: vec![socket],
        ..Default::default()
    };
    let mut recorder = Recorder::new(store.clone(), policy, Path::new("/"));

    recorder.record().unwrap();
    let history = |now| store.history(MetricsRange::Hour, true, now).unwrap();
    assert!(
        history(unix_now()).server_points.is_empty(),
        "nothing to compare with yet"
    );

    std::thread::sleep(std::time::Duration::from_millis(50));
    recorder.record().unwrap();
    let history = history(unix_now());
    assert_eq!(history.server_points.len(), 1);
    assert_eq!(history.server_points[0].containers_running, 1);
    assert!(history.server_points[0].mem_total > 0);
    let web = &history.container_series[0];
    assert_eq!(web.name, "web");
    // 100 of 1000 host ticks on two cores.
    assert_eq!(web.points[0].cpu_percent, 20.0);
    assert_eq!((web.points[0].mem_used, web.points[0].mem_limit), (1000, 2000));
    assert!(web.points[0].net_rx_rate > 0.0);
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn only_a_host_with_a_store_offers_history() {
    let directory = tempfile::tempdir().unwrap();
    let service = HostService::new(common::policy(directory.path()), HostConfig::default());
    let ask = |range: MetricsRange| {
        Request::new(GetMetricsHistoryRequest {
            range: range.into(),
            include_containers: true,
            include_databases: false,
        })
    };
    let capable = async |service: &HostService| {
        let info = service.get_agent_info(Request::new(AgentInfoRequest::default())).await;
        let capabilities = info.unwrap().into_inner().capabilities;
        capabilities.iter().any(|name| name == METRICS_HISTORY_CAPABILITY)
    };

    assert!(!capable(&service).await);
    let refused = service.get_metrics_history(ask(MetricsRange::Hour)).await.unwrap_err();
    assert_eq!(refused.code(), Code::Unimplemented);

    let store = Arc::new(open(directory.path()));
    store.record(&server(unix_now(), 12.5), &[]).unwrap();
    let service = service.with_metrics(Some(store));
    assert!(capable(&service).await);
    let answer = service.get_metrics_history(ask(MetricsRange::Hour)).await.unwrap();
    assert_eq!(answer.into_inner().server_points[0].cpu_percent, 12.5);
    let unknown = service
        .get_metrics_history(ask(MetricsRange::Unspecified))
        .await
        .unwrap_err();
    assert_eq!(unknown.code(), Code::InvalidArgument);
}

fn database(timestamp: i64) -> DatabaseSample {
    DatabaseSample {
        name: "shop".into(),
        engine: DbStudioEngine::Postgres,
        status: DbMetricsStatus::Unspecified,
        point: Some(DatabaseHistoryPoint {
            timestamp,
            connections: Some(3.0),
            connections_max: Some(4.0),
            connection_limit: Some(100),
            ops_rate: Some(5.0),
            ops_max: Some(6.0),
            read_rate: Some(7.0),
            write_rate: None,
            hit_ratio: Some(0.9),
            size_bytes: Some(4096),
        }),
    }
}

/// Recreates `table` with `columns` as its definition before the store opens the file.
fn prepare_table(directory: &Path, table: &str, columns: &str) {
    let db = rusqlite::Connection::open(directory.join("metrics.sqlite")).unwrap();
    db.execute_batch(&format!("CREATE TABLE {table} ({columns}) WITHOUT ROWID;"))
        .unwrap();
}

#[test]
fn values_follow_column_names_not_their_order() {
    let directory = tempfile::tempdir().unwrap();
    prepare_table(
        directory.path(),
        "server_samples",
        "containers_running INTEGER, net_tx_rate REAL, net_rx_rate REAL, net_tx INTEGER, net_rx INTEGER, \
         load1 REAL, disk_total INTEGER, disk_used INTEGER, mem_total INTEGER, mem_used_max INTEGER, \
         mem_used INTEGER, cpu_max REAL, cpu REAL, at INTEGER, tier INTEGER, PRIMARY KEY (tier, at)",
    );
    prepare_table(
        directory.path(),
        "container_samples",
        "block_write_rate REAL, block_read_rate REAL, net_tx_rate REAL, net_rx_rate REAL, mem_limit INTEGER, \
         mem_max INTEGER, mem_used INTEGER, cpu_max REAL, cpu REAL, name TEXT, at INTEGER, tier INTEGER, \
         PRIMARY KEY (tier, at, name)",
    );
    prepare_table(
        directory.path(),
        "db_samples",
        "size_bytes INTEGER, hit_ratio REAL, write_rate REAL, read_rate REAL, ops_max REAL, ops_rate REAL, \
         connection_limit INTEGER, connections_max REAL, connections REAL, engine INTEGER, name TEXT, \
         at INTEGER, tier INTEGER, PRIMARY KEY (tier, at, name)",
    );
    let store = open(directory.path());
    // Ten minutes, so the roll-up statements write to the reordered tables too.
    for minute in 1..=11 {
        let at = START + minute * MINUTE;
        store
            .record_all(&server(at, 5.0), &[container("web", at, 5.0)], &[database(at)])
            .unwrap();
    }
    let now = START + 11 * MINUTE;

    for (range, at) in [
        (MetricsRange::Hour, START + MINUTE),
        (MetricsRange::HalfDay, START + 10 * MINUTE),
    ] {
        let history = store.history(range, true, now).unwrap();
        assert_eq!(history.server_points[0], server(at, 5.0));
        assert_eq!(history.container_series[0].points[0], container("web", at, 5.0).1);
        let databases = store.database_history(range, now).unwrap();
        assert_eq!(databases[0].points[0], database(at).point.unwrap());
    }
}

#[test]
fn a_table_that_lost_a_column_is_an_error_not_shifted_values() {
    let directory = tempfile::tempdir().unwrap();
    let store = open(directory.path());
    store.record(&server(START, 1.0), &[]).unwrap();
    let db = rusqlite::Connection::open(directory.path().join("metrics.sqlite")).unwrap();
    db.execute_batch("ALTER TABLE server_samples RENAME COLUMN load1 TO load_one")
        .unwrap();

    for error in [
        store.history(MetricsRange::Hour, false, START).unwrap_err(),
        store.record(&server(START + MINUTE, 1.0), &[]).unwrap_err(),
    ] {
        assert!(error.to_string().contains("load1"), "{error}");
    }
}
