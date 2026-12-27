use laravel::queue::{Queueable, job};

use crate::models::Server;
use crate::models::server_cleanup::{CleanupTrigger, ServerCleanupSettings};
use crate::services::server;
use crate::services::server::cleanup::CleanupError;

#[derive(Queueable)]
pub struct RunServerCleanup {
    pub server_id: u64,
}

#[job(timeout = 30.minutes(), unique_for = 1.hours())]
impl RunServerCleanup {
    fn unique_id(&self) -> u64 {
        self.server_id
    }

    pub async fn handle(self) -> laravel::Result<()> {
        // Read again: the schedule may have been switched off while the job waited.
        let Some(settings) = ServerCleanupSettings::find(self.server_id).await? else {
            return Ok(());
        };
        if !settings.enabled {
            return Ok(());
        }
        let Some(server) = Server::find(self.server_id).await? else {
            return Ok(());
        };

        match server::cleanup::run_cleanup(&server, &settings.targets.0, CleanupTrigger::Schedule).await {
            Ok(_) => Ok(()),
            Err(CleanupError::Failed(error)) => Err(error),
            Err(skipped) => {
                tracing::warn!(server_id = self.server_id, %skipped, "scheduled cleanup did not run");
                Ok(())
            }
        }
    }
}
