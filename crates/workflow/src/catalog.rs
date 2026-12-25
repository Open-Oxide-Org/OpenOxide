use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::export::WorkflowExport;
use crate::graph::{Edge, Node, Position, WorkflowGraph};
use crate::node::{HttpMethod, NodeConfig, Port, ServiceAction};
use crate::trigger::{DeployOutcome, EventScope, WorkflowTrigger};

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("Choose the service this template works on.")]
    ServiceRequired,
}

/// The ready-made workflows OpenOxide offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateId {
    DeployFailureAlert,
    ServiceDownAlert,
    ServerOfflineAlert,
    NightlyServiceBackup,
    WebhookRollingRestart,
    HttpHealthCheck,
}

/// What a picker shows about a template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TemplateInfo {
    pub id: TemplateId,
    pub name: &'static str,
    pub description: &'static str,
    /// The template acts on one service the user picks when creating it.
    pub needs_service: bool,
}

impl TemplateId {
    pub const ALL: [Self; 6] = [
        Self::DeployFailureAlert,
        Self::ServiceDownAlert,
        Self::ServerOfflineAlert,
        Self::NightlyServiceBackup,
        Self::WebhookRollingRestart,
        Self::HttpHealthCheck,
    ];

    pub fn info(self) -> TemplateInfo {
        let (name, description, needs_service) = match self {
            Self::DeployFailureAlert => (
                "Deploy failure alert",
                "Send a notification whenever a deployment fails.",
                false,
            ),
            Self::ServiceDownAlert => (
                "Service down alert",
                "Send a notification when a failed deployment leaves a service down.",
                false,
            ),
            Self::ServerOfflineAlert => (
                "Server offline alert",
                "Send a notification when a server stops responding.",
                false,
            ),
            Self::NightlyServiceBackup => (
                "Nightly service backup",
                "Back up a service every night at 02:00 UTC and get notified if it fails.",
                true,
            ),
            Self::WebhookRollingRestart => (
                "Webhook rolling restart",
                "Restart a service whenever its webhook URL is called, and report the result.",
                true,
            ),
            Self::HttpHealthCheck => (
                "HTTP health check",
                "Request a URL every five minutes and notify you when it does not answer.",
                false,
            ),
        };

        TemplateInfo {
            id: self,
            name,
            description,
            needs_service,
        }
    }

    /// The workflow this template starts from. `service_id` fills the node of a template that
    /// [needs a service](TemplateInfo::needs_service).
    pub fn build(self, service_id: Option<u64>) -> Result<WorkflowExport, TemplateError> {
        let info = self.info();
        let service = || service_id.ok_or(TemplateError::ServiceRequired);
        let (trigger, steps, edges) = match self {
            Self::DeployFailureAlert => (
                WorkflowTrigger::DeployFinished {
                    outcome: DeployOutcome::Failed,
                    scope: EventScope::default(),
                },
                vec![notify(
                    "alert",
                    "Deployment failed",
                    "A deployment failed (service {{trigger.service_id}}): {{trigger.summary}}",
                )],
                vec![link("trigger", "alert", Port::Next)],
            ),
            Self::ServiceDownAlert => (
                WorkflowTrigger::ServiceDown {
                    scope: EventScope::default(),
                },
                vec![notify(
                    "alert",
                    "Service down",
                    "Service {{trigger.service_id}} is down: {{trigger.reason}}",
                )],
                vec![link("trigger", "alert", Port::Next)],
            ),
            Self::ServerOfflineAlert => (
                WorkflowTrigger::ServerOffline { server_id: None },
                vec![notify(
                    "alert",
                    "Server offline",
                    "Server {{trigger.server_id}} is offline: {{trigger.reason}}",
                )],
                vec![link("trigger", "alert", Port::Next)],
            ),
            Self::NightlyServiceBackup => (
                WorkflowTrigger::Schedule {
                    cron: "0 2 * * *".to_string(),
                    timezone: None,
                },
                vec![
                    step("backup", NodeConfig::BackupService { service_id: service()? }),
                    notify(
                        "failed",
                        "Nightly backup failed",
                        "The scheduled backup could not finish.",
                    ),
                ],
                vec![
                    link("trigger", "backup", Port::Next),
                    link("backup", "failed", Port::Error),
                ],
            ),
            Self::WebhookRollingRestart => (
                WorkflowTrigger::Webhook,
                vec![
                    step(
                        "restart",
                        NodeConfig::ServiceControl {
                            service_id: service()?,
                            action: ServiceAction::Restart,
                        },
                    ),
                    notify("done", "Service restarted", "The webhook restarted the service."),
                    notify("failed", "Restart failed", "The webhook could not restart the service."),
                ],
                vec![
                    link("trigger", "restart", Port::Next),
                    link("restart", "done", Port::Next),
                    link("restart", "failed", Port::Error),
                ],
            ),
            Self::HttpHealthCheck => (
                WorkflowTrigger::Schedule {
                    cron: "*/5 * * * *".to_string(),
                    timezone: None,
                },
                vec![
                    step(
                        "check",
                        NodeConfig::HttpRequest {
                            method: HttpMethod::Get,
                            url: "https://example.com/health".to_string(),
                            headers: BTreeMap::new(),
                            body: None,
                        },
                    ),
                    notify(
                        "down",
                        "Health check failed",
                        "The health check did not get a good answer.",
                    ),
                ],
                vec![link("trigger", "check", Port::Next), link("check", "down", Port::Error)],
            ),
        };

        let mut nodes = vec![step("trigger", NodeConfig::Trigger)];
        nodes.extend(steps);
        for node in &mut nodes {
            node.position = Some(place(&node.id));
        }

        Ok(WorkflowExport::new(
            info.name,
            Some(info.description.to_string()),
            trigger,
            WorkflowGraph { nodes, edges },
        ))
    }
}

fn step(id: &str, config: NodeConfig) -> Node {
    Node {
        id: id.to_string(),
        config,
        name: None,
        description: None,
        position: None,
    }
}

fn notify(id: &str, title: &str, message: &str) -> Node {
    step(
        id,
        NodeConfig::Notify {
            channel_id: None,
            title: title.to_string(),
            message: message.to_string(),
        },
    )
}

fn link(source: &str, target: &str, port: Port) -> Edge {
    Edge {
        source: source.to_string(),
        target: target.to_string(),
        port,
    }
}

/// The editor position of a node: the trigger first, then each step one column to the right, with
/// the error branch under the main one.
fn place(id: &str) -> Position {
    let (x, y) = match id {
        "trigger" => (0.0, 0.0),
        "done" => (600.0, 0.0),
        "failed" | "down" => (600.0, 120.0),
        _ => (300.0, 0.0),
    };

    Position { x, y }
}
