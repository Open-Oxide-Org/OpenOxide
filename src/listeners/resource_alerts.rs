use laravel::event::{Event, listener};

use crate::events::ServerMetricsUpdated;
use crate::jobs::SendResourceAlert;
use crate::services::notifications::resources::{self, Resource};

/// Every sample, from an agent or over SSH, is announced with this event.
#[listener]
pub async fn watch_server_resources(event: Event<ServerMetricsUpdated>) {
    let readings = [
        (Resource::Disk, event.disk_used, event.disk_total),
        (Resource::Memory, event.mem_used, event.mem_total),
    ];
    for (resource, used, total) in readings {
        let outcome = async {
            if let Some((transition, percent)) = resources::observe(event.server_id, resource, used, total).await? {
                SendResourceAlert {
                    server_id: event.server_id,
                    resource,
                    transition,
                    percent,
                }
                .dispatch()
                .await?;
            }
            Ok::<(), laravel::Error>(())
        };
        if let Err(error) = outcome.await {
            tracing::warn!(server_id = event.server_id, %error, "Could not check server resources");
        }
    }
}
