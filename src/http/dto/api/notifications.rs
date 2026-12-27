use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::InAppNotification;

#[derive(Serialize)]
pub struct NotificationResource {
    pub id: u64,
    pub level: String,
    pub title: String,
    pub body: String,
    /// A panel path such as `/services/3`.
    pub url: Option<String>,
    pub read_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

impl From<InAppNotification> for NotificationResource {
    fn from(notification: InAppNotification) -> Self {
        Self {
            id: notification.id,
            level: notification.level,
            title: notification.title,
            body: notification.body,
            url: notification.url,
            read_at: notification.read_at,
            created_at: notification.created_at,
        }
    }
}

#[derive(Serialize)]
pub struct NotificationList {
    pub unread_count: u64,
    pub results: Vec<NotificationResource>,
    pub next_page_token: Option<String>,
}
