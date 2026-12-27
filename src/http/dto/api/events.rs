//! The frames of `GET /api/v1/events`, each `{"event": …, "data": {…}}`.

use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{AgentStatus, DeploymentStatus, ServerStatus, ServiceStatus};

#[derive(Serialize)]
#[serde(tag = "event", content = "data")]
pub enum StreamEvent {
    /// Every subscription is live; anything that changes from here on is streamed.
    #[serde(rename = "ready")]
    Ready { workspace_id: u64 },
    #[serde(rename = "deployment.status")]
    DeploymentStatus {
        deployment_id: u64,
        service_id: u64,
        project_id: u64,
        status: DeploymentStatus,
    },
    #[serde(rename = "service.status")]
    ServiceStatus {
        service_id: u64,
        project_id: u64,
        status: ServiceStatus,
    },
    #[serde(rename = "server.status")]
    ServerStatus {
        server_id: u64,
        status: ServerStatus,
        agent_status: AgentStatus,
    },
    #[serde(rename = "server.metrics")]
    ServerMetrics(ServerSample),
    #[serde(rename = "notification.created")]
    NotificationCreated(PushedNotification),
}

#[derive(Serialize, Deserialize)]
pub struct ServerSample {
    pub server_id: u64,
    pub cpu_percent: f64,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
    pub load1: f64,
    pub containers_running: u32,
    pub recorded_at: String,
}

#[derive(Serialize, Deserialize)]
pub struct PushedNotification {
    pub id: u64,
    pub workspace_id: u64,
    pub level: String,
    pub title: String,
    pub body: String,
    pub url: Option<String>,
    pub created_at: Timestamp,
}
