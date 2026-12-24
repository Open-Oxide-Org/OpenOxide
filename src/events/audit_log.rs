use laravel::event::Event;

use crate::http::middleware::client_ip;
use crate::models::{AuditChange, User};

#[derive(Event)]
pub struct AuditRecorded {
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub user_email: String,
    pub action: String,
    pub category: String,
    pub resource_type: String,
    pub resource_name: Option<String>,
    pub ip_address: Option<String>,
    pub metadata: Option<String>,
    pub changes: Option<Vec<AuditChange>>,
}

impl AuditRecorded {
    pub async fn emit(
        user: &User,
        action: &str,
        category: &str,
        resource_type: &str,
        resource_name: Option<&str>,
        metadata: Option<&str>,
    ) {
        Self::new(user, action, category, resource_type, resource_name, metadata)
            .record()
            .await;
    }

    /// Like [`emit`](Self::emit), for an action that knows what it changed; see [`AuditChange::between`].
    pub async fn emit_changed(
        user: &User,
        action: &str,
        category: &str,
        resource_type: &str,
        resource_name: Option<&str>,
        metadata: Option<&str>,
        changes: Vec<AuditChange>,
    ) {
        Self {
            changes: Some(changes),
            ..Self::new(user, action, category, resource_type, resource_name, metadata)
        }
        .record()
        .await;
    }

    fn new(
        user: &User,
        action: &str,
        category: &str,
        resource_type: &str,
        resource_name: Option<&str>,
        metadata: Option<&str>,
    ) -> Self {
        Self {
            user_id: user.id,
            workspace_id: user.active_workspace_id,
            user_email: user.email.clone(),
            action: action.to_string(),
            category: category.to_string(),
            resource_type: resource_type.to_string(),
            resource_name: resource_name.map(str::to_string),
            ip_address: client_ip(),
            metadata: metadata.map(str::to_string),
            changes: None,
        }
    }

    async fn record(self) {
        let _ = self.dispatch().await;
    }
}
