//! Database metrics and query insights. The host collects and keeps them; the panel only asks.

use std::time::Duration;

use agent_grpc::Code;
use agent_grpc::v1::{
    DatabaseHistoryPoint, DbInsightsRequest, DbInsightsView, DbMetricsStatus, DbQueryEntry, DbStudioEngine,
    GetMetricsHistoryRequest, MetricsRange,
};
use host_runner::db_metrics::owner_id;
use laravel::time::Timestamp;
use serde::Serialize;
use tokio::time::timeout;

use super::registry::AgentRegistry;
use super::session::clamp;
use crate::http::dto::database_metrics::QueryView;
use crate::models::{MetricRange, Server};

const HISTORY_TIMEOUT: Duration = Duration::from_secs(5);
/// Some engines answer an insight with several statements.
const INSIGHTS_TIMEOUT: Duration = Duration::from_secs(15);
const HISTORY_LIMIT: usize = 16 << 20;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    MySql,
    MariaDb,
    MongoDb,
    Redis,
    LibSql,
    Unknown,
}

impl From<DbStudioEngine> for Engine {
    fn from(engine: DbStudioEngine) -> Self {
        match engine {
            DbStudioEngine::Postgres => Self::Postgres,
            DbStudioEngine::Mysql => Self::MySql,
            DbStudioEngine::Mariadb => Self::MariaDb,
            DbStudioEngine::Mongodb => Self::MongoDb,
            DbStudioEngine::Redis => Self::Redis,
            DbStudioEngine::Libsql => Self::LibSql,
            DbStudioEngine::Unspecified => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryStatus {
    Ok,
    AuthFailed,
    NoCredentials,
    Unreachable,
    Unsupported,
    NotEnabled,
    /// The container is gone, or the server could not be asked.
    Gone,
}

impl From<DbMetricsStatus> for QueryStatus {
    fn from(status: DbMetricsStatus) -> Self {
        match status {
            DbMetricsStatus::Ok => Self::Ok,
            DbMetricsStatus::AuthFailed => Self::AuthFailed,
            DbMetricsStatus::NoCredentials => Self::NoCredentials,
            DbMetricsStatus::Unreachable => Self::Unreachable,
            DbMetricsStatus::Unsupported => Self::Unsupported,
            DbMetricsStatus::NotEnabled => Self::NotEnabled,
            DbMetricsStatus::Unspecified => Self::Gone,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DatabaseSample {
    pub connections: Option<f64>,
    pub connections_max: Option<f64>,
    pub connection_limit: Option<i64>,
    pub ops_rate: Option<f64>,
    pub ops_max: Option<f64>,
    pub read_rate: Option<f64>,
    pub write_rate: Option<f64>,
    pub hit_ratio: Option<f64>,
    pub size_bytes: Option<i64>,
    pub recorded_at: Timestamp,
}

impl DatabaseSample {
    fn from_host(point: &DatabaseHistoryPoint) -> Option<Self> {
        Some(Self {
            connections: point.connections,
            connections_max: point.connections_max,
            connection_limit: point.connection_limit.map(clamp),
            ops_rate: point.ops_rate,
            ops_max: point.ops_max,
            read_rate: point.read_rate,
            write_rate: point.write_rate,
            hit_ratio: point.hit_ratio,
            size_bytes: point.size_bytes.map(clamp),
            recorded_at: Timestamp::from_second(point.timestamp).ok()?,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct DatabaseSeries {
    pub name: String,
    pub engine: Engine,
    pub status: QueryStatus,
    pub samples: Vec<DatabaseSample>,
}

#[derive(Debug, Serialize)]
pub struct QueryEntry {
    pub id: String,
    pub query: String,
    pub duration_ms: Option<f64>,
    pub calls: Option<i64>,
    pub mean_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub total_ms: Option<f64>,
    pub rows: Option<i64>,
    pub user: String,
    pub database: String,
    pub state: String,
    pub at: Option<Timestamp>,
}

impl From<DbQueryEntry> for QueryEntry {
    fn from(entry: DbQueryEntry) -> Self {
        Self {
            id: entry.id,
            query: entry.query,
            duration_ms: entry.duration_ms,
            calls: entry.calls.map(clamp),
            mean_ms: entry.mean_ms,
            max_ms: entry.max_ms,
            total_ms: entry.total_ms,
            rows: entry.rows.map(clamp),
            user: entry.user,
            database: entry.database,
            state: entry.state,
            at: entry.at.and_then(|at| Timestamp::from_second(at).ok()),
        }
    }
}

/// What asking the host came to.
pub enum Asked<T> {
    Answered(T),
    /// No agent, or one that predates database metrics.
    Unsupported,
    Unreachable,
    /// The host knows no such database container.
    Gone,
}

fn missing<T>(server: &Server) -> Asked<T> {
    match server.agent_version {
        Some(_) => Asked::Unreachable,
        None => Asked::Unsupported,
    }
}

fn failed<T>(server: &Server, error: agent_grpc::Status) -> Asked<T> {
    match error.code() {
        Code::Unimplemented => Asked::Unsupported,
        Code::NotFound => Asked::Gone,
        _ => {
            tracing::warn!(server_id = server.id, %error, "Could not read database metrics from the host");
            Asked::Unreachable
        }
    }
}

/// The samples of the database containers that belong to `service_id`.
pub async fn history(
    registry: &AgentRegistry,
    server: &Server,
    service_id: u64,
    range: MetricRange,
) -> Asked<Vec<DatabaseSeries>> {
    let Some(client) = registry.grpc_client(server.id) else {
        return missing(server);
    };
    let range = match range {
        MetricRange::Hour => MetricsRange::Hour,
        MetricRange::HalfDay => MetricsRange::HalfDay,
        MetricRange::Day => MetricsRange::Day,
        MetricRange::Week => MetricsRange::Week,
    };
    let request = GetMetricsHistoryRequest {
        range: range.into(),
        include_containers: false,
        include_databases: true,
    };
    let mut client = client.max_decoding_message_size(HISTORY_LIMIT);
    match timeout(HISTORY_TIMEOUT, client.get_metrics_history(request)).await {
        Ok(Ok(response)) => {
            let response = response.into_inner();
            if !response.databases_supported {
                return Asked::Unsupported;
            }
            let series = response
                .database_series
                .into_iter()
                .filter(|series| owner_id(&series.name) == Some(service_id))
                .map(|series| DatabaseSeries {
                    engine: series.engine().into(),
                    status: series.status().into(),
                    samples: series.points.iter().filter_map(DatabaseSample::from_host).collect(),
                    name: series.name,
                })
                .collect();
            Asked::Answered(series)
        }
        Ok(Err(error)) => failed(server, error),
        Err(_) => Asked::Unreachable,
    }
}

pub struct Insights {
    pub status: QueryStatus,
    pub notice: String,
    pub entries: Vec<QueryEntry>,
}

/// The caller has checked that `container` belongs to a service the user may manage.
pub async fn insights(registry: &AgentRegistry, server: &Server, container: &str, view: QueryView) -> Asked<Insights> {
    let Some(mut client) = registry.grpc_client(server.id) else {
        return missing(server);
    };
    let view = match view {
        QueryView::Active => DbInsightsView::Active,
        QueryView::Top => DbInsightsView::Top,
    };
    let request = DbInsightsRequest {
        container: container.to_string(),
        view: view.into(),
    };
    match timeout(INSIGHTS_TIMEOUT, client.db_insights(request)).await {
        Ok(Ok(response)) => {
            let response = response.into_inner();
            Asked::Answered(Insights {
                status: response.status().into(),
                notice: response.notice,
                entries: response.entries.into_iter().map(QueryEntry::from).collect(),
            })
        }
        Ok(Err(error)) => failed(server, error),
        Err(_) => Asked::Unreachable,
    }
}
