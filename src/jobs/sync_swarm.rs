use laravel::queue::{Queueable, job};

use crate::services::swarm;

/// Reads the Swarm of one server, stores the snapshot and pushes it to the owner's sessions. Queued
/// through `swarm::snapshots::request`, which keeps it to one per server and skips fresh snapshots.
#[derive(Queueable)]
pub struct SyncSwarm {
    pub server_id: u64,
}

#[job(timeout = 60.seconds())]
impl SyncSwarm {
    pub async fn handle(self) -> laravel::Result<()> {
        let outcome = swarm::snapshots::capture(&[self.server_id]).await;
        swarm::snapshots::release(self.server_id).await?;
        outcome?;

        if let Err(error) = swarm::alerts::check(self.server_id).await {
            tracing::warn!(server = self.server_id, %error, "Swarm quorum was not checked");
        }

        Ok(())
    }

    async fn failed(self, _error: &laravel::Error) -> laravel::Result<()> {
        swarm::snapshots::release(self.server_id).await
    }
}
