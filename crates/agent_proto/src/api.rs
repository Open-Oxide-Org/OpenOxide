//! Every call between the panel and a host, declared once. A new one is a method here and its
//! handler in `host_runner`; see `agent_rpc` for what each `#[rpc(..)]` shape expands to.

use agent_proto_macros::agent_rpc;

use crate::rpc::*;
use crate::status::Status;

/// A week of metrics for a few thousand containers.
const HISTORY_LIMIT: usize = 32 << 20;

#[agent_rpc]
pub trait HostApi: Send + Sync {
    async fn get_server_metrics(&self) -> Result<ServerMetricsResponse, Status>;

    #[rpc(limit = HISTORY_LIMIT)]
    async fn get_metrics_history(&self, request: GetMetricsHistoryRequest)
    -> Result<GetMetricsHistoryResponse, Status>;

    async fn get_container_states(&self) -> Result<ContainerStatesResponse, Status>;

    async fn cancel_exec(&self, request: CancelExecRequest) -> Result<(), Status>;

    /// A live snapshot; `Unimplemented` from a host that predates it.
    async fn list_processes(&self) -> Result<ProcessTable, Status>;

    async fn signal_process(&self, request: SignalProcessRequest) -> Result<(), Status>;

    // The reads below, like the process calls, are `Unimplemented` from a host that predates them.

    async fn read_journal(&self, query: JournalQuery) -> Result<JournalPage, Status>;

    async fn list_journal_units(&self) -> Result<JournalUnitList, Status>;

    /// Everything one Docker view shows, so that the panel asks once.
    #[rpc(limit = HISTORY_LIMIT)]
    async fn read_docker(&self, request: ReadDockerRequest) -> Result<Inventory, Status>;

    async fn read_firewall(&self) -> Result<FirewallReading, Status>;

    async fn list_units(&self, request: ListUnitsRequest) -> Result<UnitInventory, Status>;

    async fn lookup_unit(&self, request: LookupUnitRequest) -> Result<UnitDetails, Status>;

    async fn read_unit(&self, request: ReadUnitRequest) -> Result<UnitText, Status>;

    async fn act_on_unit(&self, request: ActOnUnitRequest) -> Result<(), Status>;

    async fn list_mounts(&self) -> Result<MountList, Status>;

    /// Dropping the call stops the walk on the host.
    async fn scan_folder(&self, request: ScanFolderRequest) -> Result<FolderUsage, Status>;

    async fn list_listening_sockets(&self) -> Result<ListeningSocketList, Status>;

    async fn search_packages(&self, request: SearchPackagesRequest) -> Result<PackageMatchList, Status>;

    async fn read_host_files(&self, request: ReadHostFilesRequest) -> Result<HostFilesContent, Status>;

    async fn apply_host_files(&self, request: ApplyHostFilesRequest) -> Result<HostFileChanges, Status>;

    async fn list_host_tree(&self, request: ListHostTreeRequest) -> Result<HostTree, Status>;

    #[rpc(limit = HISTORY_LIMIT)]
    async fn db_studio(&self, request: DbStudioRequest) -> Result<DbStudioResponse, Status>;

    async fn db_insights(&self, request: DbInsightsRequest) -> Result<DbInsightsResponse, Status>;

    #[rpc(stream)]
    async fn stream_server_metrics(&self) -> Result<ServerMetricPoint, Status>;

    #[rpc(stream)]
    async fn stream_container_stats(&self, request: StreamStatsRequest) -> Result<StatsFrame, Status>;

    #[rpc(stream)]
    async fn watch_container_states(&self) -> Result<ContainerStatesResponse, Status>;

    #[rpc(stream)]
    async fn exec_task(&self, request: ExecTaskRequest) -> Result<ExecTaskOutput, Status>;

    #[rpc(stream)]
    async fn run_script(&self, request: RunScriptRequest) -> Result<ExecTaskOutput, Status>;

    /// Runs a `host_tasks` task, answering one event per output line. `Unimplemented` from a host
    /// that predates the call or the task.
    #[rpc(stream)]
    async fn run_task(&self, request: RunTaskRequest) -> Result<ExecTaskOutput, Status>;

    #[rpc(stream)]
    async fn attach_exec(&self, request: AttachExecRequest) -> Result<ExecTaskOutput, Status>;

    /// Follows a panel unit's log file as it grows, from a byte on. It never ends by itself: the
    /// panel drops it. `Unimplemented` from a host that predates it.
    #[rpc(stream)]
    async fn tail_unit_log(&self, request: TailUnitLogRequest) -> Result<UnitLogChunk, Status>;

    /// Writes a piece of a panel log to the host that keeps it. `Unimplemented` from a host that
    /// predates it, which leaves the log on the panel.
    async fn write_unit_log(&self, request: WriteUnitLogRequest) -> Result<(), Status>;

    /// Terminal input is taken until it closes or the returned stream is dropped.
    #[rpc(bidi)]
    async fn shell(&self, open: ShellOpen) -> Result<ShellMessage, Status>;

    /// Writes the bytes to the header's destination on the host.
    #[rpc(upload)]
    async fn upload_file(&self, header: FileUploadHeader) -> Result<FileUploadResult, Status>;

    #[rpc(upload)]
    async fn apply_update(&self, header: UpdateHeader) -> Result<UpdateResult, Status>;
}
