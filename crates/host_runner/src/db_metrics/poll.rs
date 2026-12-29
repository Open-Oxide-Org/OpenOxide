//! Reads every discovered database once a minute. Only numbers leave this module.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_proto::rpc::{DatabaseHistoryPoint, DbMetricsStatus};
use futures_util::StreamExt;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::{Map, Value};

use super::stats::{self, Reading};
use super::{Database, failure, run};
use crate::db_studio::{DbEngine, DbTarget, StudioQueryResult};

/// The whole pass, so a stuck database never costs the next host sample.
const PASS_TIMEOUT: Duration = Duration::from_secs(5);
const CONCURRENT: usize = 8;
/// Sizes walk files, so they are asked for less often.
const SIZE_EVERY: Duration = Duration::from_secs(600);
/// A wrong password must not fill the database's authentication log.
const AUTH_RETRY: Duration = Duration::from_secs(600);
const MAX_STATS_BYTES: usize = 1 << 20;

const POSTGRES_STATS: &str = "SELECT \
    (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()) AS connections, \
    current_setting('max_connections')::int8 AS max_connections, \
    sum(xact_commit + xact_rollback)::int8 AS tx, sum(blks_hit)::int8 AS hits, sum(blks_read)::int8 AS misses, \
    sum(tup_returned + tup_fetched)::int8 AS rows_read, \
    sum(tup_inserted + tup_updated + tup_deleted)::int8 AS rows_written";
const POSTGRES_SIZE: &str = ", (SELECT sum(pg_database_size(oid))::int8 FROM pg_database WHERE datallowconn) AS size";
const MONGO_STATUS: &str = r#"{"serverStatus":1,"metrics":0,"locks":0,"tcmalloc":0,"repl":0,"$db":"admin"}"#;
const MONGO_SIZE: &str = r#"{"listDatabases":1,"$db":"admin"}"#;

/// One database's result of a pass.
pub struct Polled {
    pub name: String,
    pub engine: DbEngine,
    pub status: DbMetricsStatus,
    pub point: Option<DatabaseHistoryPoint>,
}

#[derive(Clone, Default)]
struct State {
    previous: Option<(Instant, Reading)>,
    size: Option<(Instant, u64)>,
    refused: Option<Refusal>,
}

/// A rejected login, and what was rejected. Kept in memory only.
#[derive(Clone)]
struct Refusal {
    at: Instant,
    status: DbMetricsStatus,
    user: Option<String>,
    password: Option<String>,
}

#[derive(Default)]
pub struct Poller {
    states: HashMap<String, State>,
}

impl Poller {
    /// `timestamp` is the minute the host's own sample was taken at.
    pub async fn poll(&mut self, databases: Vec<Database>, timestamp: i64) -> Vec<Polled> {
        let deadline = tokio::time::Instant::now() + PASS_TIMEOUT;
        let mut states = std::mem::take(&mut self.states);
        let work: Vec<_> = databases
            .into_iter()
            .map(|database| {
                let state = states.remove(&database.name).unwrap_or_default();
                (database, state)
            })
            .collect();
        let results: Vec<_> = futures_util::stream::iter(work)
            .map(|(database, mut state)| async move {
                let polled = tokio::time::timeout_at(deadline, sample(&database, &mut state, timestamp))
                    .await
                    .unwrap_or_else(|_| failed(&database, DbMetricsStatus::Unreachable));
                (polled, state)
            })
            .buffer_unordered(CONCURRENT)
            .collect()
            .await;
        // A database missed by this pass keeps its backoff.
        self.states = states
            .into_iter()
            .filter(|(_, state)| state.refused.as_ref().is_some_and(|r| r.at.elapsed() < AUTH_RETRY))
            .collect();
        results
            .into_iter()
            .map(|(polled, state)| {
                self.states.insert(polled.name.clone(), state);
                polled
            })
            .collect()
    }
}

fn failed(database: &Database, status: DbMetricsStatus) -> Polled {
    Polled {
        name: database.name.clone(),
        engine: database.target.engine,
        status,
        point: None,
    }
}

async fn sample(database: &Database, state: &mut State, timestamp: i64) -> Polled {
    if !database.reachable {
        return failed(database, DbMetricsStatus::Unsupported);
    }
    let target = &database.target;
    if let Some(refused) = &state.refused
        && refused.at.elapsed() < AUTH_RETRY
        && refused.user == target.user
        && refused.password == target.password
    {
        return failed(database, refused.status);
    }
    let want_size = state.size.is_none_or(|(at, _)| at.elapsed() >= SIZE_EVERY);
    let reading = match read(&database.target, want_size).await {
        Ok(reading) => reading,
        Err(status) => {
            let refused = matches!(status, DbMetricsStatus::AuthFailed | DbMetricsStatus::NoCredentials);
            state.refused = refused.then(|| Refusal {
                at: Instant::now(),
                status,
                user: target.user.clone(),
                password: target.password.clone(),
            });
            state.previous = None;
            return failed(database, status);
        }
    };
    state.refused = None;
    let now = Instant::now();
    if let Some(size) = reading.size_bytes {
        state.size = Some((now, size));
    }
    let rates = state
        .previous
        .replace((now, reading))
        .map(|(at, before)| stats::rates(&reading, &before, now.duration_since(at).as_secs_f64()))
        .unwrap_or_default();
    let connections = reading.connections.map(|n| n as f64);
    Polled {
        status: DbMetricsStatus::Ok,
        point: Some(DatabaseHistoryPoint {
            timestamp,
            connections,
            connections_max: connections,
            connection_limit: reading.connection_limit,
            ops_rate: rates.ops,
            ops_max: rates.ops,
            read_rate: rates.reads,
            write_rate: rates.writes,
            hit_ratio: rates.hit_ratio,
            size_bytes: state.size.map(|(_, size)| size),
        }),
        ..failed(database, DbMetricsStatus::Ok)
    }
}

async fn read(target: &DbTarget, want_size: bool) -> Result<Reading, DbMetricsStatus> {
    let has_password = target.password.is_some();
    let ask = async |query: &str| {
        run(target, query, true, 10)
            .await
            .map_err(|error| failure(&error, has_password))
    };
    Ok(match target.engine {
        DbEngine::Postgres => {
            let size = if want_size { POSTGRES_SIZE } else { "" };
            let query = format!("{POSTGRES_STATS}{size} FROM pg_stat_database");
            stats::postgres(&first_row(ask(&query).await?))
        }
        DbEngine::Redis => {
            let reply = ask("INFO").await?;
            let info = reply.rows.first().and_then(|row| row.first()).and_then(Value::as_str);
            stats::redis(info.ok_or(DbMetricsStatus::Unsupported)?)
        }
        DbEngine::MongoDb => {
            let mut reading = stats::mongo(&first_row(ask(MONGO_STATUS).await?));
            if want_size && let Ok(listed) = ask(MONGO_SIZE).await {
                reading.size_bytes = stats::count(&first_row(listed)["totalSize"]);
            }
            reading
        }
        DbEngine::LibSql => stats::libsql(&libsql_stats(target).await?),
        DbEngine::MySql | DbEngine::MariaDb => return Err(DbMetricsStatus::Unsupported),
    })
}

/// The first row as an object keyed by column.
pub(super) fn first_row(result: StudioQueryResult) -> Value {
    let row = result.rows.into_iter().next().unwrap_or_default();
    Value::Object(result.columns.into_iter().zip(row).collect::<Map<_, _>>())
}

/// Statistics of the default namespace, from the admin port.
pub(super) async fn libsql_stats(target: &DbTarget) -> Result<Value, DbMetricsStatus> {
    let unreachable = |_| DbMetricsStatus::Unreachable;
    let uri = format!("http://{}:{}/v1/namespaces/default/stats", target.host, target.port)
        .parse()
        .map_err(|_| DbMetricsStatus::Unreachable)?;
    let client = Client::builder(TokioExecutor::new()).build_http::<Empty<Bytes>>();
    let response = tokio::time::timeout(Duration::from_secs(2), client.get(uri))
        .await
        .map_err(|_| DbMetricsStatus::Unreachable)?
        .map_err(|_| DbMetricsStatus::Unreachable)?;
    if !response.status().is_success() {
        return Err(DbMetricsStatus::Unsupported);
    }
    let body = Limited::new(response.into_body(), MAX_STATS_BYTES)
        .collect()
        .await
        .map_err(unreachable)?
        .to_bytes();
    serde_json::from_slice(&body).map_err(|_| DbMetricsStatus::Unsupported)
}
