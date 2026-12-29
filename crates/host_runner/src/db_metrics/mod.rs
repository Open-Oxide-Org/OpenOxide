//! Per-database metrics and query insights for the database containers on this host.

pub mod discovery;
pub mod insights;
pub mod poll;
pub mod redact;
pub mod stats;

pub use discovery::{Database, owner_id};
pub use poll::Poller;

use agent_proto::rpc::{DbMetricsStatus, DbStudioEngine};

use crate::db_studio::{self, DbEngine, DbTarget, StudioError, StudioQueryRequest, StudioQueryResult};

/// How long one statement against a monitored database may take.
const QUERY_TIMEOUT_SECS: u32 = 2;

pub fn engine_code(engine: DbEngine) -> DbStudioEngine {
    match engine {
        DbEngine::Postgres => DbStudioEngine::Postgres,
        DbEngine::MySql => DbStudioEngine::Mysql,
        DbEngine::MariaDb => DbStudioEngine::Mariadb,
        DbEngine::MongoDb => DbStudioEngine::Mongodb,
        DbEngine::Redis => DbStudioEngine::Redis,
        DbEngine::LibSql => DbStudioEngine::Libsql,
    }
}

/// Runs one of the fixed statements of this module. Never pass anything a user typed.
pub(crate) async fn run(
    target: &DbTarget,
    query: &str,
    read_only: bool,
    limit: u32,
) -> Result<StudioQueryResult, StudioError> {
    let request = StudioQueryRequest {
        query: query.to_string(),
        read_only,
        limit: Some(limit),
        timeout_secs: Some(QUERY_TIMEOUT_SECS),
    };
    db_studio::query(target, &request).await
}

/// The status a failure stands for. The driver's text is read here and goes no further.
pub fn failure(error: &StudioError, has_password: bool) -> DbMetricsStatus {
    let text = error.message().to_ascii_lowercase();
    let auth = [
        "password authentication",
        "authentication failed",
        "authenticationfailed",
        "noauth",
        "wrongpass",
        "requires authentication",
        "no password supplied",
        "password missing",
        "invalid password",
    ]
    .iter()
    .any(|needle| text.contains(needle));
    match (auth, has_password) {
        (true, true) => DbMetricsStatus::AuthFailed,
        (true, false) => DbMetricsStatus::NoCredentials,
        (false, _) => DbMetricsStatus::Unreachable,
    }
}
