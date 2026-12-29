use std::fmt;
use std::str::FromStr;

use laravel::db::Json;
use laravel::model::{create, model, row, update};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::actions::workflows::next_run_after_now;
use crate::models::Server;
use crate::services::log_files::{self, LogKind};

pub const DEFAULT_SCHEDULE: &str = "0 3 * * *";

/// What one cleanup prunes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum CleanupTarget {
    Images,
    Containers,
    Volumes,
    BuildCache,
    Networks,
}

impl CleanupTarget {
    pub fn all() -> Vec<Self> {
        vec![
            Self::Images,
            Self::Containers,
            Self::Volumes,
            Self::BuildCache,
            Self::Networks,
        ]
    }

    /// Everything but volumes, which hold data that cannot be rebuilt.
    pub fn all_safe() -> Vec<Self> {
        vec![Self::Images, Self::Containers, Self::BuildCache, Self::Networks]
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Images => "images",
            Self::Containers => "containers",
            Self::Volumes => "volumes",
            Self::BuildCache => "build_cache",
            Self::Networks => "networks",
        }
    }
}

impl fmt::Display for CleanupTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownCleanupTarget(pub String);

impl fmt::Display for UnknownCleanupTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown cleanup target `{}`", self.0)
    }
}

impl std::error::Error for UnknownCleanupTarget {}

impl FromStr for CleanupTarget {
    type Err = UnknownCleanupTarget;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::all()
            .into_iter()
            .find(|target| target.as_str() == value)
            .ok_or_else(|| UnknownCleanupTarget(value.to_owned()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum CleanupTrigger {
    Manual,
    Schedule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum CleanupStatus {
    Running,
    Succeeded,
    Failed,
}

#[model(table = "server_cleanup_settings")]
#[derive(Default)]
pub struct ServerCleanupSettings {
    #[key]
    pub server_id: u64,
    pub enabled: bool,
    /// Five cron fields, read in UTC.
    pub schedule: String,
    #[column("targets_json")]
    pub targets: Json<Vec<CleanupTarget>>,
    pub last_run_at: Option<Timestamp>,
    pub last_status: Option<CleanupStatus>,
    pub last_reclaimed_bytes: Option<i64>,
    pub updated_at: Timestamp,
}

#[model(table = "server_cleanup_runs")]
pub struct ServerCleanupRun {
    pub id: u64,
    pub server_id: u64,
    pub trigger: CleanupTrigger,
    #[column("targets_json")]
    pub targets: Json<Vec<CleanupTarget>>,
    pub status: CleanupStatus,
    #[default]
    pub reclaimed_bytes: i64,
    #[serde(skip)]
    pub log_path: Option<String>,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
}

/// What a run reported, kept in its log file as JSON.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CleanupLog {
    pub details: Option<serde_json::Value>,
    pub error: Option<String>,
}

/// A run together with what its log file holds.
#[derive(Debug, Serialize)]
pub struct CleanupRecord {
    #[serde(flatten)]
    pub run: ServerCleanupRun,
    #[serde(flatten)]
    pub log: CleanupLog,
}

impl ServerCleanupRun {
    pub async fn log(&self) -> CleanupLog {
        let text = log_files::read(self.log_path.as_deref()).await;
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub async fn into_record(self) -> CleanupRecord {
        let log = self.log().await;
        CleanupRecord { run: self, log }
    }
}

/// Whether the scheduler can read the expression and it would ever fire.
pub fn is_valid_schedule(schedule: &str) -> bool {
    next_run_after_now(schedule, None).is_some()
}

/// The stored settings, or the unsaved defaults of a server that has none.
pub async fn get_or_default_settings(server_id: u64) -> laravel::Result<ServerCleanupSettings> {
    let stored = ServerCleanupSettings::find(server_id).await?;
    Ok(stored.unwrap_or_else(|| ServerCleanupSettings {
        server_id,
        enabled: false,
        schedule: DEFAULT_SCHEDULE.to_owned(),
        targets: Json(CleanupTarget::all_safe()),
        updated_at: laravel::now().timestamp(),
        ..Default::default()
    }))
}

/// Saves what the user chooses, leaving the last run's summary alone.
/// The caller checks `schedule` with [`is_valid_schedule`].
pub async fn upsert_settings(
    server_id: u64,
    enabled: bool,
    schedule: &str,
    targets: Vec<CleanupTarget>,
) -> laravel::Result<ServerCleanupSettings> {
    let rows = row!([ServerCleanupSettings {
        server_id: server_id,
        enabled: enabled,
        schedule: schedule,
        targets: Json(targets),
        updated_at: laravel::now(),
    }]);
    ServerCleanupSettings::upsert(
        rows,
        [ServerCleanupSettings::server_id],
        (
            ServerCleanupSettings::enabled,
            ServerCleanupSettings::schedule,
            ServerCleanupSettings::targets,
            ServerCleanupSettings::updated_at,
        ),
    )
    .await?;
    get_or_default_settings(server_id).await
}

pub async fn create_run(
    server_id: u64,
    trigger: CleanupTrigger,
    targets: Vec<CleanupTarget>,
) -> laravel::Result<ServerCleanupRun> {
    create!(ServerCleanupRun {
        server_id: server_id,
        trigger: trigger,
        targets: targets,
        status: CleanupStatus::Running,
        started_at: laravel::now(),
    })
    .await
}

/// Records how a run ended, on the run and as the server's last run.
pub async fn finish_run(
    run: &mut ServerCleanupRun,
    status: CleanupStatus,
    reclaimed_bytes: i64,
    details: Option<serde_json::Value>,
    error: Option<String>,
) -> laravel::Result<()> {
    let log = serde_json::to_string(&CleanupLog { details, error })?;
    let server = Server::find(run.server_id).await?;
    let current = run.log_path.as_deref();
    let path = log_files::save(server.as_ref(), LogKind::CleanupRun, run.id, current, &log).await?;
    update!(run {
        status: status,
        reclaimed_bytes: reclaimed_bytes,
        log_path: Some(path.as_str()),
        finished_at: Some(laravel::now()),
    })
    .await?;
    update!(
        ServerCleanupSettings::query().filter(ServerCleanupSettings::server_id.eq(run.server_id)) {
            last_run_at: Some(run.started_at),
            last_status: Some(status),
            last_reclaimed_bytes: Some(reclaimed_bytes),
        }
    )
    .await?;
    Ok(())
}

/// Newest first.
pub async fn list_runs_for_server(server_id: u64, limit: u64) -> laravel::Result<Vec<ServerCleanupRun>> {
    ServerCleanupRun::query()
        .filter(ServerCleanupRun::server_id.eq(server_id))
        .order_by(ServerCleanupRun::started_at.desc())
        .order_by(ServerCleanupRun::id.desc())
        .limit(limit)
        .get()
        .await
}

pub async fn list_enabled_settings() -> laravel::Result<Vec<ServerCleanupSettings>> {
    ServerCleanupSettings::query()
        .filter(ServerCleanupSettings::enabled.eq(true))
        .order_by(ServerCleanupSettings::server_id.asc())
        .get()
        .await
}
