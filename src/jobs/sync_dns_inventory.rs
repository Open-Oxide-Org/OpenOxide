use laravel::container::Inject;
use laravel::queue::{Queueable, job};

use crate::actions;
use crate::models::{DnsProvider, DnsZone};
use crate::services::dns::Dns;

/// Re-reads a provider's zones and their records into the local cache.
#[derive(Queueable)]
pub struct SyncDnsInventory {
    pub dns_provider_id: u64,
}

#[job(timeout = 5.minutes(), unique_for = 10.minutes())]
impl SyncDnsInventory {
    fn unique_id(&self) -> u64 {
        self.dns_provider_id
    }

    async fn handle(self, gateway: Inject<Dns>) -> laravel::Result<()> {
        let Some(mut provider) = DnsProvider::find(self.dns_provider_id).await? else {
            return Ok(());
        };
        let client = match gateway.client(&provider) {
            Ok(client) => client,
            Err(error) => {
                tracing::warn!(%error, provider = provider.id, "could not open the DNS provider");
                return Ok(());
            }
        };
        if let Err(error) = actions::dns::sync_zones(&mut provider, client.as_ref()).await? {
            tracing::warn!(%error, provider = provider.id, "could not list DNS zones");
            return Ok(());
        }
        let zones = DnsZone::query()
            .filter(DnsZone::dns_provider_id.eq(provider.id))
            .get()
            .await?;
        for mut zone in zones {
            if let Err(error) = actions::dns::sync_records(&mut zone, client.as_ref()).await? {
                tracing::warn!(%error, zone = zone.id, "could not list DNS records");
            }
        }
        Ok(())
    }
}
