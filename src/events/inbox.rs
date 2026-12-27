use laravel::event::Event;
use laravel::time::Timestamp;

/// A notification reached the user's inbox, or an unread one happened again.
#[derive(Event)]
#[event(broadcast(name = "notification.created", private = "user.{user_id}", immediately))]
pub struct NotificationPushed {
    pub(crate) user_id: u64,
    pub workspace_id: Option<u64>,
    pub id: u64,
    pub level: String,
    pub title: String,
    pub body: String,
    pub url: Option<String>,
    pub created_at: Timestamp,
}
