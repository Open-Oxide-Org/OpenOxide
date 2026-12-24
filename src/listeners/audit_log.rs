use laravel::db::Json;
use laravel::event::{Event, listener};
use laravel::model::create;

use crate::events::AuditRecorded;
use crate::models::AuditLog;

#[listener]
pub async fn record_audit_log(event: Event<AuditRecorded>) {
    let _ = create!(AuditLog {
        user_id: Some(event.user_id),
        workspace_id: event.workspace_id,
        user_email: &event.user_email,
        action: &event.action,
        category: &event.category,
        resource_type: &event.resource_type,
        resource_name: event.resource_name.clone(),
        ip_address: event.ip_address.clone(),
        metadata: event.metadata.clone(),
        changes: event.changes.clone().map(Json),
    })
    .await;
}
