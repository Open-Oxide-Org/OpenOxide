use laravel::{db, event::Event};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DashboardScope {
    Projects,
    Services,
    Deployments,
    Servers,
    Certificates,
    Tags,
    SshKeys,
    GitProviders,
    VaultProviders,
    Registries,
    Notifications,
    Schedules,
    Backups,
    AuditLogs,
    Settings,
    Networks,
}

#[derive(Event)]
#[event(broadcast(name = "dashboard.invalidated", private = "user.{user_id}", immediately))]
pub struct DashboardInvalidated {
    user_id: u64,
    pub scope: DashboardScope,
    pub id: Option<u64>,
    pub project_id: Option<u64>,
    pub service_id: Option<u64>,
}

impl DashboardInvalidated {
    pub fn new(user_id: u64, scope: DashboardScope, id: Option<u64>) -> Self {
        Self {
            user_id,
            scope,
            id,
            project_id: None,
            service_id: None,
        }
    }

    pub fn for_project(mut self, project_id: u64) -> Self {
        self.project_id = Some(project_id);
        self
    }

    pub fn for_service(mut self, service_id: u64) -> Self {
        self.service_id = Some(service_id);
        self
    }

    pub async fn after_commit(self) {
        let _ = db::after_commit(async move || {
            if let Err(error) = self.dispatch().await {
                tracing::warn!(%error, "Could not broadcast dashboard invalidation");
            }
            Ok(())
        })
        .await;
    }
}

/// The workspace the user was working in is gone for them, so an open tab must leave its pages.
/// A member someone else removed is `signed_out` too, and must leave the app altogether.
#[derive(Event)]
#[event(broadcast(name = "workspace.revoked", private = "user.{user_id}", immediately))]
pub struct WorkspaceRevoked {
    user_id: u64,
    pub signed_out: bool,
}

impl WorkspaceRevoked {
    pub fn new(user_id: u64) -> Self {
        Self {
            user_id,
            signed_out: false,
        }
    }

    pub fn signed_out(user_id: u64) -> Self {
        Self {
            user_id,
            signed_out: true,
        }
    }
}
