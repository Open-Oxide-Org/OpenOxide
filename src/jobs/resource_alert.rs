use laravel::queue::{Queueable, job};

use crate::models::{InAppNotification, NotificationLevel, Server};
use crate::services::notifications::resources::{Resource, Transition};
use crate::services::notifications::{self, NotificationEvent};

/// Tells a server's owner that its disk or memory is running out, or has recovered. Queued so that
/// a slow channel never holds up the agent session that read the sample.
#[derive(Queueable)]
pub struct SendResourceAlert {
    pub server_id: u64,
    pub resource: Resource,
    pub transition: Transition,
    pub percent: f64,
}

#[job(timeout = 2.minutes())]
impl SendResourceAlert {
    async fn handle(self) -> laravel::Result<()> {
        let Some(server) = Server::find(self.server_id).await? else {
            return Ok(());
        };
        let label = self.resource.label();
        let threshold = self.resource.threshold();
        let (level, subject, limit) = match self.transition {
            Transition::Raised => (
                NotificationLevel::Error,
                format!("{label} is almost full on {}", server.name),
                format!("The alert clears below {}%.", threshold.clear_below),
            ),
            Transition::Cleared => (
                NotificationLevel::Success,
                format!("{label} use is back to normal on {}", server.name),
                format!("It is below {}% again.", threshold.clear_below),
            ),
        };
        let body = format!("{label} is {:.1}% used. {limit}", self.percent);
        let url = format!("/servers/{}#monitoring", server.id);
        InAppNotification::push(server.user_id, server.workspace_id, level, &subject, &body, Some(&url)).await;
        notifications::dispatch_alert(
            server.user_id,
            NotificationEvent::ServerResources,
            &format!("[OpenOxide] {subject}"),
            &body,
        )
        .await;

        Ok(())
    }
}
