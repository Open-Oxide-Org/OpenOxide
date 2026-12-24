use agent_grpc::v1::{DatabaseHistoryPoint, DbMetricsStatus, DbStudioEngine, MetricsRange, ServerHistoryPoint};
use host_runner::db_metrics::stats::{self, Reading};
use host_runner::db_metrics::{discovery, failure, insights, owner_id, redact};
use host_runner::db_studio::sql::Dialect;
use host_runner::db_studio::{DbEngine, StudioError};
use host_runner::metrics_store::{DatabaseSample, MetricsStore, Tier};
use os::docker::{ContainerInspect, NetworkInspect};
use serde_json::{Value, json};

const SECRET: &str = "s3cr3t-pa55word";
const START: i64 = 1_800_000_000 / 7200 * 7200;

fn inspect(value: Value) -> ContainerInspect {
    serde_json::from_value(value).unwrap()
}

#[test]
fn containers_belong_to_the_service_their_name_says() {
    assert_eq!(owner_id("openoxide-svc-100"), Some(100));
    assert_eq!(owner_id("openoxide-svc-97_app.1.mboo4215"), Some(97));
    assert_eq!(owner_id("4-postgres-1"), Some(4));
    assert_eq!(owner_id("5_db.1.abc"), Some(5));
    assert_eq!(owner_id("openoxide-dev-panel-1"), None);
    assert_eq!(owner_id("gokploy-memcached"), None);
    assert_eq!(owner_id("4-postgres"), None);
}

#[test]
fn a_standalone_database_is_found_with_its_credentials_and_address() {
    let found = discovery::database(
        "4-postgres-1",
        &inspect(json!({
            "Id": "abc",
            "Config": { "Image": "postgres:14", "Env": ["POSTGRES_USER=app", format!("POSTGRES_PASSWORD={SECRET}")] },
            "NetworkSettings": { "Networks": { "4_default": { "IPAddress": "172.22.0.2" } } },
        })),
        None,
    )
    .unwrap();
    assert!(found.reachable);
    assert_eq!(found.target.engine, DbEngine::Postgres);
    assert_eq!((found.target.host.as_str(), found.target.port), ("172.22.0.2", 5432));
    assert_eq!(found.target.password.as_deref(), Some(SECRET));
}

#[test]
fn a_swarm_task_is_reached_through_the_gateway_bridge() {
    let task = inspect(json!({
        "Id": "task",
        "Args": ["redis-server", "--requirepass", SECRET],
        "Config": { "Image": "redis:8@sha256:00", "Labels": { "com.docker.swarm.service.name": "x_app" } },
        "NetworkSettings": { "Networks": { "openoxide-swarm": { "IPAddress": "10.0.1.6" } } },
    }));
    let gateway: NetworkInspect =
        serde_json::from_value(json!({ "Containers": { "task": { "IPv4Address": "172.19.0.5/16" } } })).unwrap();
    let found = discovery::database("openoxide-svc-97_app.1.x", &task, Some(&gateway)).unwrap();
    assert_eq!(found.target.host, "172.19.0.5");
    assert_eq!(found.target.password.as_deref(), Some(SECRET));
    // Without a gateway the overlay address is never used.
    assert!(
        !discovery::database("openoxide-svc-97_app.1.x", &task, None)
            .unwrap()
            .reachable
    );
}

#[test]
fn libsql_is_asked_on_its_admin_port_and_other_images_are_not_databases() {
    let libsql = |args: Value| {
        inspect(json!({
            "Args": args,
            "Config": { "Image": "ghcr.io/tursodatabase/libsql-server:v0.24.32" },
            "NetworkSettings": { "Networks": { "openoxide": { "IPAddress": "172.21.0.2" } } },
        }))
    };
    let found = discovery::database(
        "openoxide-svc-100",
        &libsql(json!(["-c", "sqld --admin-listen-addr 0.0.0.0:5000"])),
        None,
    )
    .unwrap();
    assert_eq!(found.target.port, 5000);
    let without = discovery::database("openoxide-svc-100", &libsql(json!(["-c", "sqld"])), None).unwrap();
    assert!(!without.reachable);

    let app = inspect(json!({ "Config": { "Image": "activepieces/activepieces:0.35.0" } }));
    assert!(discovery::database("4-activepieces-1", &app, None).is_none());
}

#[test]
fn engine_reports_are_read() {
    let redis = stats::redis(
        "# Clients\r\nconnected_clients:4\r\nmaxclients:10000\r\n# Memory\r\nused_memory:2048\r\n\
         total_commands_processed:90\r\nkeyspace_hits:30\r\nkeyspace_misses:10\r\n",
    );
    assert_eq!(redis.connections, Some(3));
    assert_eq!(
        (redis.connection_limit, redis.size_bytes, redis.ops),
        (Some(10000), Some(2048), Some(90))
    );
    assert_eq!((redis.hits, redis.misses), (Some(30), Some(10)));

    let mongo = stats::mongo(&json!({
        "connections": { "current": 5, "available": 995 },
        "opcounters": { "insert": 1, "query": 2, "update": 3, "delete": 4, "getmore": 5, "command": 6 },
        "wiredTiger": { "cache": { "pages requested from the cache": 100, "pages read into cache": 20 } },
    }));
    assert_eq!((mongo.connections, mongo.connection_limit), (Some(5), Some(1000)));
    assert_eq!((mongo.ops, mongo.reads, mongo.writes), (Some(21), Some(7), Some(8)));
    assert_eq!((mongo.hits, mongo.misses), (Some(80), Some(20)));

    let libsql = stats::libsql(&json!({
        "query_count": 7, "rows_read_count": 9, "rows_written_count": 2, "storage_bytes_used": 4096,
    }));
    assert_eq!(
        (libsql.ops, libsql.reads, libsql.writes, libsql.size_bytes),
        (Some(7), Some(9), Some(2), Some(4096))
    );
    assert_eq!((libsql.connections, libsql.hits), (None, None));

    let postgres = stats::postgres(&json!({ "connections": 3, "max_connections": "100", "tx": 50, "size": 1024 }));
    assert_eq!((postgres.connections, postgres.connection_limit), (Some(3), Some(100)));
    assert_eq!(
        (postgres.ops, postgres.size_bytes, postgres.hits),
        (Some(50), Some(1024), None)
    );
}

#[test]
fn a_reset_counter_and_an_idle_cache_have_no_rate() {
    let reading = |ops, hits, misses| Reading {
        ops: Some(ops),
        hits: Some(hits),
        misses: Some(misses),
        ..Reading::default()
    };
    let rates = stats::rates(&reading(160, 90, 30), &reading(100, 60, 20), 60.0);
    assert_eq!((rates.ops, rates.hit_ratio), (Some(1.0), Some(75.0)));
    assert_eq!(rates.reads, None);

    let reset = stats::rates(&reading(5, 1, 0), &reading(100, 60, 20), 60.0);
    assert_eq!((reset.ops, reset.hit_ratio), (None, None));

    let idle = stats::rates(&reading(100, 60, 20), &reading(100, 60, 20), 60.0);
    assert_eq!((idle.ops, idle.hit_ratio), (Some(0.0), None));
}

#[test]
fn sql_loses_its_literals_and_comments() {
    let clean = redact::sql(
        "SELECT \"col1\" FROM t1 WHERE email = 'a@b.com' AND n > 42.5 AND id = $1 -- token abc\n/* x */ AND b = E'a\\'b'",
        Dialect::Postgres,
    );
    assert_eq!(
        clean,
        "SELECT \"col1\" FROM t1 WHERE email = ? AND n > ? AND id = $1 \n AND b = ?"
    );
    assert_eq!(
        redact::sql("SELECT $q$hidden$q$, 0xFF, 1e-3", Dialect::Postgres),
        "SELECT ?, ?, ?"
    );
    assert_eq!(
        redact::sql("SELECT * FROM t WHERE a = \"secret\"", Dialect::Sqlite),
        "SELECT * FROM t WHERE a = ?"
    );
    // Cut off text cannot be read with certainty.
    assert_eq!(redact::sql("SELECT 'unfinished", Dialect::Postgres), redact::WITHHELD);
    assert_eq!(
        redact::sql("ALTER ROLE app PASSWORD 'x'", Dialect::Postgres),
        redact::WITHHELD
    );
    assert!(redact::sql(&format!("SELECT {}", "a, ".repeat(2000)), Dialect::Postgres).len() <= 2052);
}

#[test]
fn redis_and_mongo_commands_lose_their_values() {
    let words = |line: &str| line.split(' ').map(str::to_string).collect::<Vec<_>>();
    assert_eq!(redact::redis(&words("set user:1 hunter2 EX 60")), "SET user:1 ? ? ?");
    assert_eq!(redact::redis(&words("AUTH admin hunter2")), "AUTH ? ?");
    assert_eq!(redact::redis(&words("config set requirepass hunter2")), "CONFIG ? ? ?");

    let entry = insights::mongo_entry(&json!({
        "op": "query", "ns": "shop.users", "millis": 120, "ts": "2026-12-23T10:00:00Z",
        "command": { "find": "users", "filter": { "email": SECRET, "age": { "$gt": 30 } }, "lsid": { "id": "x" } },
    }));
    assert!(!entry.query.contains(SECRET) && !entry.query.contains("30"));
    assert!(entry.query.contains("users") && entry.query.contains("email") && !entry.query.contains("lsid"));
    assert_eq!((entry.duration_ms, entry.database.as_str()), (Some(120.0), "shop"));
    assert!(entry.at.is_some());
}

#[test]
fn query_entries_are_redacted_as_they_are_read() {
    let slow = insights::slowlog_entry(&json!([3, START, 15000, ["SET", "k", SECRET], "1.2.3.4:5", ""])).unwrap();
    assert_eq!(
        (slow.id.as_str(), slow.duration_ms, slow.query.as_str()),
        ("3", Some(15.0), "SET k ?")
    );

    let active = insights::postgres_entry(&json!({
        "pid": 9, "usename": "app", "datname": "db", "state": "active", "wait_event": "Lock: tuple",
        "ms": 12.5, "query": format!("UPDATE u SET p = '{SECRET}'"),
    }));
    assert_eq!(active.query, "UPDATE u SET p = ?");
    assert_eq!(active.state, "active · Lock: tuple");

    let libsql = insights::libsql_entries(&json!({
        "slowest_queries": [{ "elapsed_ms": 8, "query": "SELECT * FROM t WHERE a = 'x'", "rows_read": 2, "rows_written": 1 }],
        "top_queries": [{ "query": "SELECT * FROM t WHERE a = 'y'", "rows_read": 2, "rows_written": 1 }],
    }));
    assert_eq!(
        (libsql.len(), libsql[0].query.as_str(), libsql[0].rows),
        (1, "SELECT * FROM t WHERE a = ?", Some(3))
    );

    let own = json!({ "client": "1.2.3.4:5", "command": { "aggregate": 1, "pipeline": [{ "$currentOp": {} }] } });
    assert!(!insights::is_client_operation(&own));
    assert!(insights::is_client_operation(
        &json!({ "client": "x", "command": { "find": "users" } })
    ));
}

#[test]
fn authentication_failures_are_told_apart() {
    let refused = StudioError::Unreachable("password authentication failed for user \"app\"".into());
    assert_eq!(failure(&refused, true), DbMetricsStatus::AuthFailed);
    assert_eq!(
        failure(&StudioError::invalid("NOAUTH Authentication required."), false),
        DbMetricsStatus::NoCredentials
    );
    assert_eq!(
        failure(&StudioError::Unreachable("connection refused".into()), true),
        DbMetricsStatus::Unreachable
    );
}

fn sample(name: &str, at: i64, ops: Option<f64>) -> DatabaseSample {
    DatabaseSample {
        name: name.into(),
        engine: DbStudioEngine::Redis,
        status: DbMetricsStatus::Ok,
        point: Some(DatabaseHistoryPoint {
            timestamp: at,
            connections: ops,
            connections_max: ops,
            ops_rate: ops,
            ops_max: ops,
            size_bytes: ops.map(|ops| ops as u64 * 100),
            ..Default::default()
        }),
    }
}

fn server(timestamp: i64) -> ServerHistoryPoint {
    ServerHistoryPoint {
        timestamp,
        ..Default::default()
    }
}

#[test]
fn database_samples_roll_up_skipping_unknown_rates_and_expire() {
    let directory = tempfile::tempdir().unwrap();
    let store = MetricsStore::open(&directory.path().join("metrics.sqlite")).unwrap();
    let name = "openoxide-svc-1";
    for minute in 1..=11 {
        let at = START + minute * 60;
        // The first minute has no rate yet; it must not count as zero.
        let ops = (minute > 1).then_some(minute as f64);
        store.record_all(&server(at), &[], &[sample(name, at, ops)]).unwrap();
    }
    let now = START + 11 * 60;
    let hour = store.database_history(MetricsRange::Hour, now).unwrap();
    assert_eq!(hour[0].points.len(), 11);
    assert_eq!(hour[0].points[0].ops_rate, None);

    let half_day = store.database_history(MetricsRange::HalfDay, now).unwrap();
    let rolled = &half_day[0].points[0];
    assert_eq!(rolled.timestamp, START + 600);
    // Minutes 2..=10.
    assert_eq!(
        (rolled.ops_rate, rolled.ops_max, rolled.size_bytes),
        (Some(6.0), Some(10.0), Some(1000))
    );
    assert_eq!(rolled.hit_ratio, None);

    let later = now + Tier::OneMinute.retention() + 60;
    store.record_all(&server(later), &[], &[]).unwrap();
    assert!(store.database_history(MetricsRange::Hour, later).unwrap().is_empty());
}

#[test]
fn a_database_that_cannot_be_read_still_has_a_status() {
    let directory = tempfile::tempdir().unwrap();
    let store = MetricsStore::open(&directory.path().join("metrics.sqlite")).unwrap();
    let failed = DatabaseSample {
        name: "openoxide-svc-2".into(),
        engine: DbStudioEngine::Postgres,
        status: DbMetricsStatus::AuthFailed,
        point: None,
    };
    store.record_all(&server(START), &[], &[failed]).unwrap();
    let series = store.database_history(MetricsRange::Hour, START).unwrap();
    assert_eq!(series[0].status(), DbMetricsStatus::AuthFailed);
    assert!(series[0].points.is_empty());
}
