use laravel::queue::{Queueable, job};

use crate::services::wireguard::sync;

/// Brings the hosts of one mesh up to date and reads their statistics.
#[derive(Queueable)]
pub struct SyncWireguardNetwork {
    pub network_id: u64,
}

#[job(timeout = 30.minutes())]
impl SyncWireguardNetwork {
    pub async fn handle(self) -> laravel::Result<()> {
        sync::run(self.network_id).await.map(drop)
    }
}
