use laravel::event::Event;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{WorkflowRunStatus, WorkflowStepKind, WorkflowStepStatus};

/// One step of a run as the pages show it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StepSnapshot {
    pub node_id: String,
    pub kind: WorkflowStepKind,
    pub status: WorkflowStepStatus,
    pub exit_code: Option<i32>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

/// A run's state after it or one of its steps changed, pushed to every open session of the owner.
#[derive(Event)]
#[event(broadcast(name = "workflow.run", private = "user.{user_id}", immediately))]
pub struct WorkflowRunChanged {
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub workflow_id: u64,
    pub run_id: u64,
    /// The run's status; `run_status` for the pages that read it by that name.
    pub status: WorkflowRunStatus,
    pub run_status: WorkflowRunStatus,
    /// The step that changed, when the event was caused by one.
    pub step_id: Option<String>,
    pub step_status: Option<WorkflowStepStatus>,
    pub wake_at: Option<Timestamp>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub steps: Vec<StepSnapshot>,
}

/// A service went down: its deployment failed and nothing was left serving.
#[derive(Event)]
pub struct ServiceDown {
    pub service_id: u64,
    pub reason: String,
}

/// A backup run of a service ended in failure.
#[derive(Event)]
pub struct BackupFailed {
    pub service_id: u64,
    pub backup_id: u64,
    pub output: String,
}

/// A push to a service's repository reached the git webhook.
#[derive(Event)]
pub struct GitPushed {
    pub service_id: u64,
    pub branch: String,
    pub commit: Option<String>,
}
