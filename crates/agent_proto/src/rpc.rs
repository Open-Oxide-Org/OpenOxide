//! Requests and replies of every call a panel makes on a host.

use serde::{Deserialize, Serialize};

pub use os::disk::usage::{FolderUsage, Inodes, MountUsage, UsageEntry, UsageKind};
pub use os::docker::inventory::{Inventory, InventoryKind};
pub use os::firewall::{FirewallProbe, FirewalldProbe};
pub use os::journal::{JournalEntry, JournalPage, JournalPriority, JournalQuery, JournalSince, JournalSource};
pub use os::network::listening::{ListeningSocket, SocketProtocol};
pub use os::package::PackageCandidate;
pub use os::service::{UnitDetail, UnitDetails, UnitInventory, UnitKind, UnitName, UnitTextKind, UnitVerb};

pub use os::process::table::{
    ProcessEntry, ProcessScope, ProcessSignal, ProcessState, ProcessTable, Protection, SignalTarget,
};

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
pub struct RunTaskRequest {
    /// The task as JSON, which only `host_tasks` reads.
    #[serde(skip)]
    pub stdin: Vec<u8>,
    pub timeout_seconds: u32,
    /// The host runs each id at most once.
    pub command_id: String,
    /// Keep running when the stream drops, for `AttachExec` to rejoin.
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
stdin_body!(ExecTaskRequest, RunScriptRequest, RunTaskRequest);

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

/// Where the panel's transient units write their output, as `<unit>.log`.
pub const UNIT_LOG_DIR: &str = "/var/log/openoxide";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailUnitLogRequest {
    pub unit: String,
    /// The first byte wanted.
    pub from: u64,
}

impl Body for TailUnitLogRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteUnitLogRequest {
    pub unit: String,
    /// The file is cut here before `data` is written; `None` appends.
    pub offset: Option<u64>,
    pub data: String,
    /// Deletes the file instead of writing it.
    pub remove: bool,
}

impl Body for WriteUnitLogRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitLogChunk {
    #[serde(skip)]
    pub data: Vec<u8>,
    /// Where in the file `data` starts.
    pub offset: u64,
}

impl Body for UnitLogChunk {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        Some((FrameKind::Data, &self.data))
    }

    fn set_body(&mut self, _: FrameKind, bytes: Vec<u8>) {
        self.data = bytes;
    }
}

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

impl Body for ProcessTable {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalProcessRequest {
    pub target: SignalTarget,
    pub signal: ProcessSignal,
}

impl Body for SignalProcessRequest {}

impl Body for JournalQuery {}
impl Body for JournalPage {}
impl Body for UnitInventory {}
impl Body for UnitDetails {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalUnitList {
    pub units: Vec<String>,
}

impl Body for JournalUnitList {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListUnitsRequest {
    pub kind: UnitKind,
    /// A host that predates it reads everything.
    #[serde(default)]
    pub detail: UnitDetail,
}

impl Body for ListUnitsRequest {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupUnitRequest {
    pub name: UnitName,
}

impl Body for LookupUnitRequest {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadUnitRequest {
    pub name: UnitName,
    pub text: UnitTextKind,
}

impl Body for ReadUnitRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitText {
    pub text: String,
}

impl Body for UnitText {}

/// The host does not judge the unit; the panel has refused critical ones before it asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActOnUnitRequest {
    pub name: UnitName,
    pub verb: UnitVerb,
}

impl Body for ActOnUnitRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountList {
    pub mounts: Vec<MountUsage>,
}

impl Body for MountList {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanFolderRequest {
    pub path: String,
}

impl Body for ScanFolderRequest {}
impl Body for FolderUsage {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListeningSocketList {
    pub sockets: Vec<ListeningSocket>,
}

impl Body for ListeningSocketList {}

/// Files read together, all confined to `root`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadHostFilesRequest {
    pub root: String,
    pub files: Vec<HostFileRead>,
}

impl Body for ReadHostFilesRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostFileRead {
    /// Relative to the request's root.
    pub path: String,
    pub from_byte: u64,
    pub max_bytes: u64,
    /// Read the last `max_bytes` and ignore `from_byte`.
    pub from_end: bool,
}

/// One entry per requested file, in order; their bytes follow one another in `data`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostFilesContent {
    pub files: Vec<HostFileInfo>,
    #[serde(skip)]
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostFileInfo {
    /// A regular file exists there and resolves inside the root.
    pub found: bool,
    pub size: u64,
    pub length: u64,
    /// More of the file follows what was returned.
    pub truncated: bool,
}

impl HostFilesContent {
    /// Each file's info with its bytes.
    pub fn entries(&self) -> impl Iterator<Item = (HostFileInfo, &[u8])> {
        let mut rest = self.data.as_slice();
        self.files.iter().map(move |info| {
            let length = usize::try_from(info.length).unwrap_or(usize::MAX).min(rest.len());
            let (bytes, after) = rest.split_at(length);
            rest = after;
            (*info, bytes)
        })
    }
}

impl Body for HostFilesContent {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        Some((FrameKind::Data, &self.data))
    }

    fn set_body(&mut self, _: FrameKind, bytes: Vec<u8>) {
        self.data = bytes;
    }
}

/// Changes applied in order under `root`; the first failure stops the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyHostFilesRequest {
    pub root: String,
    pub ops: Vec<HostFileOp>,
}

impl Body for ApplyHostFilesRequest {}

/// Paths are relative to the request's root; an empty one is the root itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HostFileOp {
    Mkdir {
        path: String,
    },
    /// Renamed into place. An existing file keeps its mode and owner; `mode` is for a new one.
    Write {
        path: String,
        content: String,
        mode: u32,
        /// Keep the previous version as `<path>.bak`.
        backup: bool,
        create_only: bool,
    },
    /// Creates the file if missing and sets its mode.
    Touch {
        path: String,
        mode: u32,
    },
    Delete {
        path: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostFileChange {
    Changed,
    /// Already as asked.
    Unchanged,
    /// A `create_only` write found the file.
    Exists,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostFileChanges {
    pub changes: Vec<HostFileChange>,
}

impl Body for HostFileChanges {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListHostTreeRequest {
    pub root: String,
    pub max_depth: u32,
}

impl Body for ListHostTreeRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostTree {
    /// Directories and regular files; symlinks are left out.
    pub entries: Vec<HostTreeEntry>,
}

impl Body for HostTree {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostTreeEntry {
    /// Relative to the root.
    pub path: String,
    pub is_directory: bool,
    pub size: u64,
    /// Unix seconds.
    pub modified_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPackagesRequest {
    pub query: String,
}

impl Body for SearchPackagesRequest {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageMatchList {
    pub packages: Vec<PackageCandidate>,
}

impl Body for PackageMatchList {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadDockerRequest {
    pub kind: InventoryKind,
}

impl Body for ReadDockerRequest {}
impl Body for Inventory {}

/// The firewall and the sockets it guards, read together.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirewallReading {
    pub probe: FirewallProbe,
    pub sockets: Vec<ListeningSocket>,
}

impl Body for FirewallReading {}
