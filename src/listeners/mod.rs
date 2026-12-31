mod agent;
mod audit_log;
mod auth;
mod dashboard;
#[cfg(feature = "devtools")]
mod dev_jobs;
mod notify_deployment;
mod resource_alerts;
mod workflow;

pub use agent::{notify_agent_auto_healed, notify_agent_recovered, notify_agent_stale};
pub use audit_log::record_audit_log;
pub use auth::{
    record_failed_login, record_login, record_logout, record_password_reset, record_password_reset_request,
    record_recovery_code_used, record_recovery_codes_generated, record_two_factor_disabled, record_two_factor_enabled,
    record_two_factor_failed,
};
pub use dashboard::{backup_changed, schedule_changed, setup_changed};
#[cfg(feature = "devtools")]
pub use dev_jobs::record_job_outcome;
pub use notify_deployment::send_deployment_notifications;
pub use resource_alerts::watch_server_resources;
pub use workflow::{
    start_workflows_on_backup_failed, start_workflows_on_deploy, start_workflows_on_git_push,
    start_workflows_on_server_offline, start_workflows_on_service_down,
};
