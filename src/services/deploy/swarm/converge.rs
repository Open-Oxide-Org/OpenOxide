//! How long to wait for a rolling update; the rules that read one live in `host_tasks`, where a
//! manager's host runs them too.

pub use host_tasks::{
    JobProgress, Observation, SUPERSEDED, SWARM_DEFAULT_MONITOR_NS as DEFAULT_MONITOR_NS,
    SWARM_MIN_UPDATE_TIMEOUT_MS as MIN_UPDATE_TIMEOUT_MS, SWARM_POLL_MS as DEFAULT_POLL_INTERVAL_MS,
    SWARM_UPDATE_TIMEOUT_BUFFER_MS as UPDATE_TIMEOUT_BUFFER_MS, ServiceSnapshot, TaskInfo, Tracker, all_tasks_running,
    job_progress, latest_task_failure, no_rollout_reported, swarm_failure_message as failure_message, timeout_message,
};
pub use os::docker::core::types::UpdateState;

use host_tasks::{RolloutPhase, rollout_phase_ms, rollout_window_ms};

use super::settings::UpdateConfig;

fn phase(config: &UpdateConfig) -> RolloutPhase {
    RolloutPhase {
        parallelism: config.parallelism,
        delay_ns: config.delay,
        monitor_ns: config.monitor,
    }
}

/// `batches * monitor + (batches - 1) * delay`, defaults as in Dokploy (parallelism 1, monitor 30s).
pub fn phase_timeout_ms(config: Option<&UpdateConfig>, replicas: u64) -> u64 {
    rollout_phase_ms(config.map(phase).as_ref(), replicas)
}

/// Update phase + rollback phase + buffer, never below ten minutes.
pub fn update_timeout_ms(update: Option<&UpdateConfig>, rollback: Option<&UpdateConfig>, replicas: u64) -> u64 {
    rollout_window_ms(update.map(phase).as_ref(), rollback.map(phase).as_ref(), replicas)
}
