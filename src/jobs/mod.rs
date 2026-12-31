//! Deploys and server setups are queued jobs, not `laravel::workflow` runs. Each is one host
//! operation measured in minutes with no durable sleeps or external waits, and replaying a partly
//! finished one is unsafe, whereas workflow steps retry by default. `workflow::cancel` also lets the
//! running step finish, so `DeployService` would still need its own cancellation poll. Double
//! execution is prevented by claiming the row's `Queued` status, plus a per-server lease for setup.

pub mod agent;
pub mod analytics;
pub mod deploy_log;
pub mod deploy_service;
#[cfg(feature = "devtools")]
pub mod dev_probe;
pub mod install_certificate;
pub mod panel_backup;
pub mod probe_server_health;
pub mod resource_alert;
pub mod retention;
pub mod run_package_operation;
pub mod run_schedule;
pub mod run_server_cleanup;
pub mod run_workflow;
pub mod service_backup;
pub mod setup_server;
pub mod swarm_operation;
pub mod sync_dns_inventory;
pub mod sync_routes;
pub mod sync_swarm;
pub mod sync_wireguard;

pub use agent::{
    CheckAgentHeartbeat, EnsureHostTools, PruneAgentCommands, PruneServerMetrics, ReconcileAgentVersions, RecoverAgent,
    RollUpMetrics, UpdateAgent,
};
pub use analytics::{PruneServiceAnalytics, SyncAccessLogs};
pub use deploy_service::DeployService;
pub use install_certificate::{InstallCertificate, RemoveCertificate};
pub use panel_backup::RunPanelBackup;
pub use probe_server_health::ProbeServerHealth;
pub use resource_alert::SendResourceAlert;
pub use retention::{
    OptimizeDatabase, PruneAuditLogs, PruneDeployments, PruneOrphanLogs, PruneQueueTables, PruneScheduleRuns,
    PruneWorkflowRuns,
};
pub use run_package_operation::RunPackageOperation;
pub use run_schedule::RunSchedule;
pub use run_server_cleanup::RunServerCleanup;
pub use run_workflow::RunWorkflow;
pub use service_backup::{BackupOperation, RunServiceBackup};
pub use setup_server::SetupServer;
pub use swarm_operation::{RunSwarmOperation, SwarmOperation};
pub use sync_dns_inventory::SyncDnsInventory;
pub use sync_routes::SyncRoutes;
pub use sync_swarm::SyncSwarm;
pub use sync_wireguard::SyncWireguardNetwork;
