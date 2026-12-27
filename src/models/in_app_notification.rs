use laravel::model::{BelongsTo, create, model, update};
use laravel::time::Timestamp;

use crate::events::NotificationPushed;
use crate::models::{User, Workspace};
use crate::services::push;

const MAX_BODY_CHARS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationLevel {
    Success,
    Error,
    Warning,
}

#[model]
pub struct InAppNotification {
    pub id: u64,
    pub user_id: u64,
    /// Absent on rows from before notifications were scoped, which `/api/v1` never shows.
    pub workspace_id: Option<u64>,
    pub level: String,
    pub title: String,
    pub body: String,
    pub url: Option<String>,
    pub read_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}

impl InAppNotification {
    /// Adds to the user's inbox. A failure is logged, never surfaced to the work being reported.
    /// `workspace_id` is the reported resource's; without one it lands in the user's personal workspace.
    pub async fn push(
        user_id: u64,
        workspace_id: Option<u64>,
        level: NotificationLevel,
        title: &str,
        body: &str,
        url: Option<&str>,
    ) {
        let workspace_id = match workspace_id {
            Some(id) => Some(id),
            None => Workspace::personal_of(user_id)
                .await
                .ok()
                .flatten()
                .map(|workspace| workspace.id),
        };
        let in_workspace = match workspace_id {
            Some(id) => Self::workspace_id.eq(Some(id)),
            None => Self::workspace_id.is_null(),
        };
        let level = match level {
            NotificationLevel::Success => "success",
            NotificationLevel::Error => "error",
            NotificationLevel::Warning => "warning",
        };
        let body: String = body.chars().take(MAX_BODY_CHARS).collect();
        // Something that fails every minute must not fill the inbox, so an unread twin is
        // brought up to date instead of repeated.
        let repeated = update!(Self::query().filter(
            Self::user_id.eq(user_id)
                & Self::title.eq(title)
                & Self::body.eq(body.as_str())
                & Self::read_at.is_null()
                & in_workspace.clone()
        ) {
            created_at: laravel::now(),
            updated_at: laravel::now(),
        })
        .await;
        if matches!(repeated, Ok(count) if count > 0) {
            let twin = Self::query()
                .filter(
                    Self::user_id.eq(user_id)
                        & Self::title.eq(title)
                        & Self::body.eq(body.as_str())
                        & Self::read_at.is_null()
                        & in_workspace,
                )
                .first()
                .await;
            if let Ok(Some(twin)) = twin {
                twin.announce().await;
            }
            return;
        }
        let created = create!(InAppNotification {
            user_id: user_id,
            workspace_id: workspace_id,
            level: level,
            title: title,
            body: body.as_str(),
            url: url,
        })
        .await;
        match created {
            Ok(created) => {
                // Only here: a repeat of an unread notification must not buzz the phone again.
                push::dispatch(&created);
                created.announce().await;
            }
            Err(error) => tracing::warn!(user_id, %error, "could not store the notification"),
        }
    }

    async fn announce(self) {
        let event = NotificationPushed {
            user_id: self.user_id,
            workspace_id: self.workspace_id,
            id: self.id,
            level: self.level,
            title: self.title,
            body: self.body,
            url: self.url,
            created_at: self.created_at,
        };
        if let Err(error) = event.dispatch().await {
            tracing::debug!(%error, "Could not broadcast the notification");
        }
    }
}
