//! Requests and replies of every call a panel makes on a host.

use serde::{Deserialize, Serialize};

use crate::codec::FrameKind;
use crate::wire::Body;

/// Terminal environment the panel's browser terminal expects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalEnv {
    pub term: Option<String>,
    pub colorterm: Option<String>,
    pub clicolor: Option<String>,
    pub lang: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellOpen {
    /// A container to exec into; empty for the host itself.
    pub container: String,
    pub shell: String,
    pub cols: u32,
    pub rows: u32,
    #[serde(default)]
    pub env: TerminalEnv,
}

/// The panel sends `Input`, `Resize` and `Close`; the host sends the rest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellMessage {
    Input(#[serde(skip)] Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
    Output(#[serde(skip)] Vec<u8>),
    Exit { exit_code: i32 },
    Error { message: String },
}

impl Body for ShellMessage {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        match self {
            Self::Input(data) | Self::Output(data) => Some((FrameKind::Data, data)),
            _ => None,
        }
    }

    fn set_body(&mut self, _: FrameKind, bytes: Vec<u8>) {
        if let Self::Input(data) | Self::Output(data) = self {
            *data = bytes;
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecTaskRequest {
    pub container: String,
    pub command: String,
    pub working_directory: String,
    pub timeout_seconds: u32,
    #[serde(skip)]
    pub stdin: Vec<u8>,
    /// When set, the host runs each id at most once.
    pub command_id: String,
    /// With a `command_id`: keep running when the stream drops, for `AttachExec` to rejoin.
    pub detach: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunScriptRequest {
    pub script: String,
    #[serde(skip)]
    pub stdin: Vec<u8>,
    pub timeout_seconds: u32,
    pub command_id: String,
    pub detach: bool,
}

macro_rules! stdin_body {
    ($($request:ty),*) => {$(
        impl Body for $request {
            fn body(&self) -> Option<(FrameKind, &[u8])> {
                Some((FrameKind::Data, &self.stdin))
            }

            fn set_body(&mut self, _: FrameKind, bytes: Vec<u8>) {
                self.stdin = bytes;
            }
        }
    )*};
}
stdin_body!(ExecTaskRequest, RunScriptRequest);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecTaskOutputKind {
    Stdout,
    Stderr,
    Exit,
    Error,
    #[default]
    #[serde(other)]
    Unspecified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecTaskOutput {
    pub kind: ExecTaskOutputKind,
    #[serde(skip)]
    pub data: Vec<u8>,
    pub exit_code: i32,
    pub error: String,
    /// Position in a detached command's output, from 1; 0 otherwise.
    pub seq: u64,
}

impl Body for ExecTaskOutput {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        let kind = match self.kind {
            ExecTaskOutputKind::Stderr => FrameKind::Stderr,
            _ => FrameKind::Data,
        };
        Some((kind, &self.data))
    }

    fn set_body(&mut self, _: FrameKind, bytes: Vec<u8>) {
        self.data = bytes;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachExecRequest {
    pub command_id: String,
    pub after_seq: u64,
}

impl Body for AttachExecRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelExecRequest {
    pub command_id: String,
}

impl Body for CancelExecRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamStatsRequest {
    pub container_ids: Vec<String>,
    pub stream: bool,
}

impl Body for StreamStatsRequest {}

/// One `docker stats --format {{json .}}`-shaped line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatsFrame {
    pub json_line: String,
}

impl Body for StatsFrame {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUploadHeader {
    pub destination: String,
    pub total_size: u64,
    /// SHA-256 in hex; empty skips the check.
    pub checksum_sha256: String,
}

impl Body for FileUploadHeader {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUploadResult {
    pub bytes_written: u64,
    pub destination: String,
}

impl Body for FileUploadResult {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateHeader {
    pub sha256: String,
    pub total_size: u64,
}

impl Body for UpdateHeader {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub sha256: String,
}

impl Body for UpdateResult {}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerMetricPoint {
    pub timestamp: i64,
    pub cpu: f64,
    pub mem_used_gb: f64,
    pub mem_total_gb: f64,
    pub disk_used_gb: f64,
    pub disk_total_gb: f64,
    pub network_in: f64,
    pub network_out: f64,
    pub uptime: u64,
    pub load1: f64,
    pub load5: f64,
    pub load15: f64,
    pub cpu_breakdown: Option<CpuBreakdown>,
    pub cpu_per_core: Vec<f64>,
    pub mem_cache_gb: f64,
    pub swap_used_gb: f64,
    pub swap_total_gb: f64,
    pub disk_read_rate: f64,
    pub disk_write_rate: f64,
    pub disk_util: f64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub temperatures: Vec<Temperature>,
    pub containers_running: Option<u32>,
}

impl Body for ServerMetricPoint {}

/// Shares of all CPU time in percent; `user` and `nice` exclude guest time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CpuBreakdown {
    pub user: f64,
    pub system: f64,
    pub nice: f64,
    pub iowait: f64,
    pub irq: f64,
    pub softirq: f64,
    pub steal: f64,
    pub idle: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Temperature {
    pub sensor: String,
    pub celsius: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub cpu_model: String,
    pub cpu_cores: i32,
    pub os: String,
    pub kernel: String,
    pub arch: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerMetricsResponse {
    pub host: Option<HostInfo>,
    pub metrics: Vec<ServerMetricPoint>,
}

impl Body for ServerMetricsResponse {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerStatePoint {
    pub container_id: String,
    pub name: String,
    pub state: String,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerStatesResponse {
    pub containers: Vec<ContainerStatePoint>,
}

impl Body for ContainerStatesResponse {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbStudioEngine {
    Postgres = 1,
    Mysql = 2,
    Mariadb = 3,
    Mongodb = 4,
    Redis = 5,
    Libsql = 6,
    #[default]
    #[serde(other)]
    Unspecified = 0,
}

impl DbStudioEngine {
    /// The engine a host stored as `code` (`engine as i32`).
    pub fn from_code(code: i32) -> Self {
        [
            Self::Postgres,
            Self::Mysql,
            Self::Mariadb,
            Self::Mongodb,
            Self::Redis,
            Self::Libsql,
        ]
        .into_iter()
        .find(|engine| *engine as i32 == code)
        .unwrap_or_default()
    }
}

/// Where the host connects. Resolved by the panel; never sent to the browser.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbStudioTarget {
    pub engine: DbStudioEngine,
    pub host: String,
    pub port: u32,
    pub database: Option<String>,
    pub user: Option<String>,
    pub password: Option<String>,
}

impl std::fmt::Debug for DbStudioTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbStudioTarget")
            .field("engine", &self.engine)
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbSchemaList {
    pub pattern: String,
    pub cursor: Option<String>,
    pub limit: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbQuery {
    pub query: String,
    pub read_only: bool,
    pub limit: u32,
    pub timeout_secs: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbOperation {
    Schema(DbSchemaList),
    Query(DbQuery),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbStudioRequest {
    pub target: Option<DbStudioTarget>,
    pub operation: Option<DbOperation>,
}

impl Body for DbStudioRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbSchemaItem {
    pub name: String,
    pub schema: Option<String>,
    pub row_count: Option<i64>,
    pub r#type: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbSchemaPage {
    pub database: Option<String>,
    pub items: Vec<DbSchemaItem>,
    pub cursor: Option<String>,
    pub databases: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbQueryResult {
    pub columns: Vec<String>,
    /// One JSON array per row.
    pub rows_json: Vec<String>,
    pub truncated: bool,
    pub affected_rows: Option<u64>,
    pub elapsed_ms: u64,
    pub notice: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbStudioResult {
    Schema(DbSchemaPage),
    Query(DbQueryResult),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbStudioResponse {
    pub result: Option<DbStudioResult>,
}

impl Body for DbStudioResponse {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricsRange {
    Hour,
    HalfDay,
    Day,
    Week,
    #[default]
    #[serde(other)]
    Unspecified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetMetricsHistoryRequest {
    pub range: MetricsRange,
    pub include_containers: bool,
    pub include_databases: bool,
}

impl Body for GetMetricsHistoryRequest {}

/// Everything is ordered oldest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GetMetricsHistoryResponse {
    pub server_points: Vec<ServerHistoryPoint>,
    pub container_series: Vec<ContainerSeries>,
    pub database_series: Vec<DatabaseSeries>,
    /// False from hosts that predate database metrics.
    pub databases_supported: bool,
}

impl Body for GetMetricsHistoryResponse {}

/// Averages over the interval that ends at `timestamp`; sizes are bytes, rates bytes per second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerHistoryPoint {
    pub timestamp: i64,
    pub cpu_percent: f64,
    pub cpu_max: f64,
    pub mem_used: u64,
    pub mem_used_max: u64,
    pub mem_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
    pub load1: f64,
    /// Cumulative counters since boot.
    pub net_rx: u64,
    pub net_tx: u64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub containers_running: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ContainerSeries {
    pub name: String,
    pub points: Vec<ContainerHistoryPoint>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContainerHistoryPoint {
    pub timestamp: i64,
    pub cpu_percent: f64,
    pub cpu_max: f64,
    pub mem_used: u64,
    pub mem_max: u64,
    pub mem_limit: u64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub block_read_rate: f64,
    pub block_write_rate: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbMetricsStatus {
    Ok,
    AuthFailed,
    Unreachable,
    Unsupported,
    NotEnabled,
    NoCredentials,
    #[default]
    #[serde(other)]
    Unspecified,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DatabaseSeries {
    pub name: String,
    pub engine: DbStudioEngine,
    pub status: DbMetricsStatus,
    pub points: Vec<DatabaseHistoryPoint>,
}

/// A field is absent when the engine does not report it, or no rate can be told yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseHistoryPoint {
    pub timestamp: i64,
    pub connections: Option<f64>,
    pub connections_max: Option<f64>,
    pub connection_limit: Option<u64>,
    pub ops_rate: Option<f64>,
    pub ops_max: Option<f64>,
    pub read_rate: Option<f64>,
    pub write_rate: Option<f64>,
    pub hit_ratio: Option<f64>,
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbInsightsView {
    Active,
    Top,
    #[default]
    #[serde(other)]
    Unspecified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbInsightsRequest {
    pub container: String,
    pub view: DbInsightsView,
}

impl Body for DbInsightsRequest {}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DbInsightsResponse {
    pub status: DbMetricsStatus,
    pub engine: DbStudioEngine,
    pub entries: Vec<DbQueryEntry>,
    pub notice: String,
}

impl Body for DbInsightsResponse {}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DbQueryEntry {
    pub id: String,
    pub query: String,
    pub duration_ms: Option<f64>,
    pub calls: Option<u64>,
    pub mean_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub total_ms: Option<f64>,
    pub rows: Option<u64>,
    pub user: String,
    pub database: String,
    pub state: String,
    /// Unix seconds.
    pub at: Option<i64>,
}
