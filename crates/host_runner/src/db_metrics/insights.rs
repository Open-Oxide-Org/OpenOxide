//! Active and slowest queries, asked of the database when someone looks. Nothing is stored.

use std::collections::HashSet;

use agent_grpc::v1::{DbInsightsResponse, DbInsightsView, DbMetricsStatus, DbQueryEntry};
use serde_json::Value;

use super::poll::{first_row, libsql_stats};
use super::stats::count;
use super::{Database, engine_code, failure, redact, run};
use crate::db_studio::sql::Dialect;
use crate::db_studio::{DbEngine, DbTarget, StudioError, StudioQueryResult};

const LIMIT: usize = 50;
const MAX_MONGO_DATABASES: usize = 5;

const POSTGRES_ACTIVE: &str = "SELECT pid, usename, datname, state, \
    concat_ws(': ', wait_event_type, wait_event) AS wait_event, \
    (extract(epoch FROM clock_timestamp() - query_start) * 1000)::float8 AS ms, \
    extract(epoch FROM query_start)::int8 AS at, query \
    FROM pg_stat_activity \
    WHERE backend_type = 'client backend' AND state <> 'idle' AND pid <> pg_backend_pid() \
    ORDER BY query_start LIMIT 50";
const POSTGRES_TOP: &str = "SELECT queryid::text AS id, query, calls::int8 AS calls, \
    mean_exec_time::float8 AS mean_ms, max_exec_time::float8 AS max_ms, total_exec_time::float8 AS total_ms, \
    rows::int8 AS rows FROM pg_stat_statements \
    WHERE query NOT LIKE '%pg_stat%' AND query NOT LIKE '%pg_database_size%' \
    ORDER BY total_exec_time DESC LIMIT 50";
/// Reads the catalogs only: asking a view that is not there puts an `ERROR:` in the server's log.
const POSTGRES_TOP_READY: &str = "SELECT \
    EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'pg_stat_statements') \
        AND to_regclass('pg_stat_statements') IS NOT NULL AS installed, \
    EXISTS (SELECT 1 FROM pg_settings WHERE name = 'pg_stat_statements.max') AS preloaded, \
    EXISTS (SELECT 1 FROM pg_attribute \
        WHERE attrelid = to_regclass('pg_stat_statements') AND attname = 'total_exec_time') AS timed";

#[derive(Default)]
struct Answer {
    entries: Vec<DbQueryEntry>,
    notice: String,
}

impl Answer {
    fn note(notice: &str) -> Self {
        Self {
            notice: notice.into(),
            ..Self::default()
        }
    }
}

type Outcome = Result<Answer, (DbMetricsStatus, String)>;

pub async fn insights(database: &Database, view: DbInsightsView) -> DbInsightsResponse {
    let target = &database.target;
    let outcome = if !database.reachable {
        Err((
            DbMetricsStatus::Unsupported,
            "This database cannot be asked for statistics from its server.".into(),
        ))
    } else {
        let active = view == DbInsightsView::Active;
        match target.engine {
            DbEngine::Postgres => postgres(target, active).await,
            DbEngine::Redis => redis(target, active).await,
            DbEngine::MongoDb => mongo(target, active).await,
            DbEngine::LibSql => libsql(target, active).await,
            DbEngine::MySql | DbEngine::MariaDb => Err((
                DbMetricsStatus::Unsupported,
                "Query insights are not collected for this database yet.".into(),
            )),
        }
    };
    let (status, answer) = match outcome {
        Ok(answer) => (DbMetricsStatus::Ok, answer),
        Err((status, notice)) => (status, Answer::note(&notice)),
    };
    DbInsightsResponse {
        status: status.into(),
        engine: engine_code(target.engine).into(),
        entries: answer.entries,
        notice: answer.notice,
    }
}

/// The driver's text never travels: only the status and a fixed sentence.
fn refused(target: &DbTarget, error: &StudioError) -> (DbMetricsStatus, String) {
    let status = failure(error, target.password.is_some());
    let notice = match status {
        DbMetricsStatus::AuthFailed => "The database rejected the password the container was started with.",
        DbMetricsStatus::NoCredentials => "The database wants a password the container was not started with.",
        _ => "The database did not answer.",
    };
    (status, notice.into())
}

async fn ask(target: &DbTarget, query: &str) -> Result<StudioQueryResult, (DbMetricsStatus, String)> {
    run(target, query, false, LIMIT as u32 + 1)
        .await
        .map_err(|error| refused(target, &error))
}

/// Each row as an object keyed by column.
fn objects(result: StudioQueryResult) -> impl Iterator<Item = Value> {
    let columns = result.columns;
    result
        .rows
        .into_iter()
        .map(move |row| Value::Object(columns.iter().cloned().zip(row).collect()))
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

pub fn postgres_entry(row: &Value) -> DbQueryEntry {
    DbQueryEntry {
        id: count(&row["pid"]).map_or_else(|| text(&row["id"]), |pid| pid.to_string()),
        query: redact::sql(row["query"].as_str().unwrap_or_default(), Dialect::Postgres),
        duration_ms: row["ms"].as_f64(),
        calls: count(&row["calls"]),
        mean_ms: row["mean_ms"].as_f64(),
        max_ms: row["max_ms"].as_f64(),
        total_ms: row["total_ms"].as_f64(),
        rows: count(&row["rows"]),
        user: text(&row["usename"]),
        database: text(&row["datname"]),
        state: [text(&row["state"]), text(&row["wait_event"])]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        at: row["at"].as_i64(),
    }
}

async fn postgres(target: &DbTarget, active: bool) -> Outcome {
    if active {
        let found = run(target, POSTGRES_ACTIVE, true, LIMIT as u32)
            .await
            .map_err(|error| refused(target, &error))?;
        return Ok(Answer {
            entries: objects(found).map(|row| postgres_entry(&row)).collect(),
            notice: String::new(),
        });
    }
    postgres_top(|query| run(target, query, true, LIMIT as u32))
        .await
        .map(|entries| Answer {
            entries,
            notice: String::new(),
        })
        .map_err(|error| match error {
            TopError::NotEnabled => (
                DbMetricsStatus::NotEnabled,
                "Top queries need the pg_stat_statements extension: add it to shared_preload_libraries, \
                 restart the database and run CREATE EXTENSION pg_stat_statements."
                    .into(),
            ),
            TopError::Outdated => (
                DbMetricsStatus::Unsupported,
                "Top queries need PostgreSQL 13 or newer.".into(),
            ),
            TopError::Failed(error) => refused(target, &error),
        })
}

/// Why there are no top queries to show.
#[derive(Debug)]
pub enum TopError {
    NotEnabled,
    Outdated,
    Failed(StudioError),
}

/// Asked on every look, so a newly created extension is seen at once.
pub async fn postgres_top<F, Fut>(ask: F) -> Result<Vec<DbQueryEntry>, TopError>
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = Result<StudioQueryResult, StudioError>>,
{
    let ready = first_row(ask(POSTGRES_TOP_READY).await.map_err(TopError::Failed)?);
    let is = |column: &str| ready[column].as_bool() == Some(true);
    if !is("installed") || !is("preloaded") {
        return Err(TopError::NotEnabled);
    }
    if !is("timed") {
        return Err(TopError::Outdated);
    }
    let found = ask(POSTGRES_TOP).await.map_err(TopError::Failed)?;
    Ok(objects(found).map(|row| postgres_entry(&row)).collect())
}

/// `SLOWLOG GET` replies `[id, unix time, microseconds, arguments, client, name]`.
pub fn slowlog_entry(item: &Value) -> Option<DbQueryEntry> {
    let words: Vec<String> = item
        .get(3)?
        .as_array()?
        .iter()
        .map(|word| word.as_str().map_or_else(|| word.to_string(), str::to_string))
        .collect();
    Some(DbQueryEntry {
        id: count(item.get(0)?)?.to_string(),
        at: item.get(1)?.as_i64(),
        duration_ms: Some(count(item.get(2)?)? as f64 / 1000.0),
        query: redact::redis(&words),
        ..DbQueryEntry::default()
    })
}

async fn redis(target: &DbTarget, active: bool) -> Outcome {
    if active {
        return Ok(Answer::note(
            "Redis runs one command at a time and keeps no list of running ones. See the slow log.",
        ));
    }
    let found = ask(target, "SLOWLOG GET 50").await?;
    Ok(Answer {
        entries: found
            .rows
            .iter()
            .filter_map(|row| slowlog_entry(row.first()?))
            .collect(),
        notice: "Commands over the slowlog-log-slower-than threshold (10 ms by default). \
                 Only the command and its first key are kept."
            .into(),
    })
}

/// A `$currentOp` or `system.profile` document.
pub fn mongo_entry(row: &Value) -> DbQueryEntry {
    let namespace = text(&row["ns"]);
    let command = redact::mongo(&row["command"]);
    DbQueryEntry {
        id: row["opid"].as_i64().map(|id| id.to_string()).unwrap_or_default(),
        query: format!("{} {namespace} {command}", text(&row["op"])).trim().to_string(),
        duration_ms: row["microsecs_running"]
            .as_f64()
            .map(|micros| micros / 1000.0)
            .or_else(|| row["millis"].as_f64()),
        rows: count(&row["nreturned"]),
        user: text(&row["user"]),
        database: namespace.split('.').next().unwrap_or_default().to_string(),
        state: if row["waitingForLock"].as_bool() == Some(true) {
            "waiting for lock".into()
        } else {
            text(&row["planSummary"])
        },
        at: row["ts"]
            .as_str()
            .and_then(|at| mongodb::bson::DateTime::parse_rfc3339_str(at).ok())
            .map(|at| at.timestamp_millis() / 1000),
        ..DbQueryEntry::default()
    }
}

/// Operations of clients, without the monitoring connections' own.
pub fn is_client_operation(row: &Value) -> bool {
    let command = &row["command"];
    let internal = ["$currentOp", "hello", "isMaster", "ismaster", "serverStatus"];
    row["client"].is_string()
        && !internal.iter().any(|name| command.get(name).is_some())
        && command["pipeline"][0].get("$currentOp").is_none()
}

async fn mongo(target: &DbTarget, active: bool) -> Outcome {
    if active {
        let pipeline = r#"{"aggregate":1,"pipeline":[{"$currentOp":{}},{"$match":{"active":true}},{"$limit":200}],"cursor":{},"$db":"admin"}"#;
        let found = ask(target, pipeline).await?;
        return Ok(Answer {
            entries: objects(found)
                .filter(is_client_operation)
                .take(LIMIT)
                .map(|row| mongo_entry(&row))
                .collect(),
            notice: String::new(),
        });
    }
    let listed = first_row(ask(target, r#"{"listDatabases":1,"nameOnly":true,"$db":"admin"}"#).await?);
    let databases = listed["databases"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|database| database["name"].as_str())
        .filter(|name| !["admin", "config", "local"].contains(name))
        .take(MAX_MONGO_DATABASES);
    let mut entries = Vec::new();
    let mut profiling = false;
    for name in databases {
        let level = serde_json::json!({ "profile": -1, "$db": name }).to_string();
        profiling |= count(&first_row(ask(target, &level).await?)["was"]).is_some_and(|was| was > 0);
        let find = serde_json::json!({ "find": "system.profile", "sort": { "ts": -1 }, "limit": LIMIT, "$db": name })
            .to_string();
        entries.extend(objects(ask(target, &find).await?).map(|row| mongo_entry(&row)));
    }
    if !profiling && entries.is_empty() {
        return Err((
            DbMetricsStatus::NotEnabled,
            "MongoDB's profiler is off, so it records no slow operations. Turn it on with \
             db.setProfilingLevel(1, { slowms: 100 }); it adds some overhead."
                .into(),
        ));
    }
    entries.sort_by(|a, b| b.duration_ms.unwrap_or(0.0).total_cmp(&a.duration_ms.unwrap_or(0.0)));
    entries.truncate(LIMIT);
    Ok(Answer {
        entries,
        notice: "The slowest operations in the profiler's recent history.".into(),
    })
}

/// The statistics' `top_queries` (by rows touched) and `slowest_queries` (by time).
pub fn libsql_entries(stats: &Value) -> Vec<DbQueryEntry> {
    let list = |name: &str| stats[name].as_array().cloned().unwrap_or_default();
    // A statement can be on both lists; the slowest comes first because it carries the time.
    let mut seen = HashSet::new();
    list("slowest_queries")
        .into_iter()
        .chain(list("top_queries"))
        .filter_map(|item| {
            Some(DbQueryEntry {
                query: redact::sql(item["query"].as_str()?, Dialect::Sqlite),
                duration_ms: item["elapsed_ms"].as_f64(),
                rows: count(&item["rows_read"])
                    .zip(count(&item["rows_written"]))
                    .map(|(read, written)| read.saturating_add(written)),
                ..DbQueryEntry::default()
            })
        })
        .filter(|entry| seen.insert(entry.query.clone()))
        .take(LIMIT)
        .collect()
}

async fn libsql(target: &DbTarget, active: bool) -> Outcome {
    if active {
        return Ok(Answer::note(
            "SQLite and libSQL have no list of running queries and no query log.",
        ));
    }
    let stats = libsql_stats(target)
        .await
        .map_err(|status| (status, "The database did not answer.".to_string()))?;
    Ok(Answer {
        entries: libsql_entries(&stats),
        notice: "libSQL keeps no query log. These are the few heaviest statements its statistics remember.".into(),
    })
}
