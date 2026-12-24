use laravel::auth::policy;
use laravel::db::Json;
use laravel::model::{BelongsTo, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use workflow::{NodeKind, RunStatus, StepStatus, WorkflowGraph, WorkflowTrigger};

use crate::models::{User, can_use};

/// [`workflow::RunStatus`] as a column; the crate cannot derive `Enum` for its own types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRunStatus {
    Queued,
    Running,
    Waiting,
    Succeeded,
    Failed,
    Cancelled,
}

impl WorkflowRunStatus {
    pub const ACTIVE: [Self; 3] = [Self::Queued, Self::Running, Self::Waiting];
    /// Held by a worker, as opposed to parked or finished.
    pub const WORKING: [Self; 2] = [Self::Queued, Self::Running];
}

impl From<RunStatus> for WorkflowRunStatus {
    fn from(status: RunStatus) -> Self {
        match status {
            RunStatus::Queued => Self::Queued,
            RunStatus::Running => Self::Running,
            RunStatus::Waiting => Self::Waiting,
            RunStatus::Succeeded => Self::Succeeded,
            RunStatus::Failed => Self::Failed,
            RunStatus::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepStatus {
    Pending,
    Running,
    Waiting,
    Succeeded,
    Failed,
    Skipped,
}

impl From<StepStatus> for WorkflowStepStatus {
    fn from(status: StepStatus) -> Self {
        match status {
            StepStatus::Pending => Self::Pending,
            StepStatus::Running => Self::Running,
            StepStatus::Waiting => Self::Waiting,
            StepStatus::Succeeded => Self::Succeeded,
            StepStatus::Failed => Self::Failed,
            StepStatus::Skipped => Self::Skipped,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepKind {
    Trigger,
    RunCommand,
    DeployService,
    HttpRequest,
    Condition,
    Delay,
    Notify,
    ServiceControl,
    BackupService,
    SwarmScale,
    RunWorkflow,
    ResourceAction,
}

impl From<NodeKind> for WorkflowStepKind {
    fn from(kind: NodeKind) -> Self {
        match kind {
            NodeKind::Trigger => Self::Trigger,
            NodeKind::RunCommand => Self::RunCommand,
            NodeKind::DeployService => Self::DeployService,
            NodeKind::HttpRequest => Self::HttpRequest,
            NodeKind::Condition => Self::Condition,
            NodeKind::Delay => Self::Delay,
            NodeKind::Notify => Self::Notify,
            NodeKind::ServiceControl => Self::ServiceControl,
            NodeKind::BackupService => Self::BackupService,
            NodeKind::SwarmScale => Self::SwarmScale,
            NodeKind::RunWorkflow => Self::RunWorkflow,
            NodeKind::ResourceAction => Self::ResourceAction,
        }
    }
}

/// What started a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowTriggerKind {
    Manual,
    Schedule,
    Webhook,
    DeployFinished,
    GitPush,
    ServiceDown,
    BackupFailed,
    ServerOffline,
    /// Started by a `RunWorkflow` node of another workflow.
    SubWorkflow,
}

#[model]
pub struct Workflow {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub name: String,
    pub description: Option<String>,
    pub trigger: Json<WorkflowTrigger>,
    pub graph: Json<WorkflowGraph>,
    #[default]
    pub enabled: bool,
    /// The secret segment of the public `POST /webhooks/workflows/{hash}` URL.
    pub webhook_hash: Option<String>,
    pub next_run_at: Option<Timestamp>,
    pub last_run_at: Option<Timestamp>,
    pub last_status: Option<WorkflowRunStatus>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}

#[model(table = "workflow_runs")]
pub struct WorkflowRun {
    pub id: u64,
    pub workflow_id: u64,
    #[default]
    pub status: WorkflowRunStatus,
    pub trigger_kind: WorkflowTriggerKind,
    #[serde(skip)]
    pub trigger_payload: Option<String>,
    /// The run's log file, relative to the log root.
    #[serde(skip)]
    pub log_path: Option<String>,
    /// When a waiting run is due to carry on.
    pub wake_at: Option<Timestamp>,
    /// Where a waiting run stopped, as the workflow crate's `Checkpoint`.
    #[serde(skip)]
    pub checkpoint: Option<String>,
    /// The graph as it was when the run was queued.
    #[serde(skip)]
    pub graph: Option<String>,
    /// The run of the workflow that started this one as a sub-workflow.
    pub parent_run_id: Option<u64>,
    #[default]
    pub depth: i32,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub workflow: BelongsTo<Workflow>,
}

impl WorkflowRun {
    /// The run's output read from its file.
    pub async fn output(&self) -> String {
        crate::services::log_files::read(self.log_path.as_deref()).await
    }
}

#[model(table = "workflow_run_steps")]
pub struct WorkflowRunStep {
    pub id: u64,
    pub workflow_run_id: u64,
    pub node_id: String,
    pub kind: WorkflowStepKind,
    pub status: WorkflowStepStatus,
    pub exit_code: Option<i32>,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    /// The deployment this step started.
    pub deployment_id: Option<u64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Whether a worker should carry on with a run, judged from reading its status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunSignal {
    Running,
    /// The run was cancelled, closed or deleted.
    Stopped,
    /// The status could not be read, which is no reason to stop the run.
    Unknown,
}

impl RunSignal {
    pub fn from_lookup<E>(status: Result<Option<WorkflowRunStatus>, E>) -> Self {
        match status {
            Ok(Some(WorkflowRunStatus::Running)) => Self::Running,
            Ok(_) => Self::Stopped,
            Err(_) => Self::Unknown,
        }
    }
}

pub struct WorkflowPolicy;

#[policy]
impl WorkflowPolicy {
    pub fn view(user: &User, workflow: &Workflow) -> bool {
        can_use(user, workflow.user_id, workflow.workspace_id)
    }

    pub fn update(user: &User, workflow: &Workflow) -> bool {
        can_use(user, workflow.user_id, workflow.workspace_id)
    }

    pub fn delete(user: &User, workflow: &Workflow) -> bool {
        can_use(user, workflow.user_id, workflow.workspace_id)
    }
}
