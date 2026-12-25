use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Narrows an event trigger to one resource. A field left empty matches any resource in the workspace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<u64>,
}

impl EventScope {
    fn admits(&self, subject: &EventSubject) -> bool {
        fn agrees(wanted: Option<u64>, actual: Option<u64>) -> bool {
            wanted.is_none_or(|wanted| actual == Some(wanted))
        }
        agrees(self.service_id, subject.service_id)
            && agrees(self.server_id, subject.server_id)
            && agrees(self.project_id, subject.project_id)
    }
}

/// Which finished deployments a trigger reacts to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeployOutcome {
    #[default]
    Any,
    Succeeded,
    Failed,
}

/// What starts a workflow.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkflowTrigger {
    #[default]
    Manual,
    Schedule {
        cron: String,
        /// IANA zone the cron expression is read in. `None` is UTC.
        timezone: Option<String>,
    },
    Webhook,
    DeployFinished {
        #[serde(default)]
        outcome: DeployOutcome,
        #[serde(flatten)]
        scope: EventScope,
    },
    GitPush {
        /// Only pushes to this branch; `None` is any branch.
        #[serde(default)]
        branch: Option<String>,
        #[serde(flatten)]
        scope: EventScope,
    },
    ServiceDown {
        #[serde(flatten)]
        scope: EventScope,
    },
    BackupFailed {
        #[serde(flatten)]
        scope: EventScope,
    },
    ServerOffline {
        #[serde(default)]
        server_id: Option<u64>,
    },
}

/// The resources an event concerns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventSubject {
    pub service_id: Option<u64>,
    pub server_id: Option<u64>,
    pub project_id: Option<u64>,
}

/// Something that happened in OpenOxide that a workflow can start on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkflowEvent {
    DeployFinished {
        subject: EventSubject,
        deployment_id: u64,
        succeeded: bool,
        summary: String,
    },
    GitPush {
        subject: EventSubject,
        branch: String,
        commit: Option<String>,
    },
    ServiceDown {
        subject: EventSubject,
        reason: String,
    },
    BackupFailed {
        subject: EventSubject,
        backup_id: u64,
        output: String,
    },
    ServerOffline {
        server_id: u64,
        reason: String,
    },
}

impl WorkflowEvent {
    /// Whether `trigger` starts on this event.
    pub fn matches(&self, trigger: &WorkflowTrigger) -> bool {
        match (trigger, self) {
            (WorkflowTrigger::DeployFinished { outcome, scope }, Self::DeployFinished { subject, succeeded, .. }) => {
                let outcome_matches = match outcome {
                    DeployOutcome::Any => true,
                    DeployOutcome::Succeeded => *succeeded,
                    DeployOutcome::Failed => !*succeeded,
                };
                outcome_matches && scope.admits(subject)
            }
            (
                WorkflowTrigger::GitPush { branch, scope },
                Self::GitPush {
                    subject,
                    branch: pushed,
                    ..
                },
            ) => branch.as_deref().is_none_or(|wanted| wanted == pushed) && scope.admits(subject),
            (WorkflowTrigger::ServiceDown { scope }, Self::ServiceDown { subject, .. }) => scope.admits(subject),
            (WorkflowTrigger::BackupFailed { scope }, Self::BackupFailed { subject, .. }) => scope.admits(subject),
            (WorkflowTrigger::ServerOffline { server_id }, Self::ServerOffline { server_id: offline, .. }) => {
                server_id.is_none_or(|wanted| wanted == *offline)
            }
            _ => false,
        }
    }

    /// The value `{{trigger.*}}` reads for a run this event starts.
    pub fn payload(&self) -> Value {
        match self {
            Self::DeployFinished {
                subject,
                deployment_id,
                succeeded,
                summary,
            } => json!({
                "event": "deploy_finished",
                "service_id": subject.service_id,
                "server_id": subject.server_id,
                "project_id": subject.project_id,
                "deployment_id": deployment_id,
                "status": if *succeeded { "succeeded" } else { "failed" },
                "summary": summary,
            }),
            Self::GitPush {
                subject,
                branch,
                commit,
            } => json!({
                "event": "git_push",
                "service_id": subject.service_id,
                "server_id": subject.server_id,
                "project_id": subject.project_id,
                "branch": branch,
                "commit": commit,
            }),
            Self::ServiceDown { subject, reason } => json!({
                "event": "service_down",
                "service_id": subject.service_id,
                "server_id": subject.server_id,
                "project_id": subject.project_id,
                "reason": reason,
            }),
            Self::BackupFailed {
                subject,
                backup_id,
                output,
            } => json!({
                "event": "backup_failed",
                "service_id": subject.service_id,
                "server_id": subject.server_id,
                "project_id": subject.project_id,
                "backup_id": backup_id,
                "output": output,
            }),
            Self::ServerOffline { server_id, reason } => json!({
                "event": "server_offline",
                "server_id": server_id,
                "reason": reason,
            }),
        }
    }
}
