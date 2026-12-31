//! The dev inspector's test job.

use laravel::queue::{Queueable, job};

use crate::models::Server;
use crate::services::devtools::probes::{self, ProbeKind};

#[derive(Queueable)]
pub struct DevProbe {
    /// Calls this server; without one the job does nothing.
    pub server_id: Option<u64>,
}

#[job(timeout = 1.minutes())]
impl DevProbe {
    async fn handle(self) -> laravel::Result<()> {
        if let Some(id) = self.server_id {
            let server = Server::find_or_fail(id).await?;
            probes::call(&server, ProbeKind::Queued)
                .await
                .map_err(laravel::Error::msg)?;
        }
        Ok(())
    }
}
