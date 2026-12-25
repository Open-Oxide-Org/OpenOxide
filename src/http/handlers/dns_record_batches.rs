use laravel::auth::Authenticated;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::dns::DeleteDnsRecords;
use crate::http::handlers::dns_records::{audit_deleted, client, refreshed};
use crate::models::{DnsRecord, DnsZone, User};
use crate::services::dns::Dns;

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    mut dns_zone: DnsZone,
    gateway: Inject<Dns>,
    Valid(form): Valid<DeleteDnsRecords>,
) -> laravel::Result<Redirect> {
    let (_, client) = client(&user, &dns_zone, &gateway).await?;
    let records = DnsRecord::query()
        .filter(DnsRecord::dns_zone_id.eq(dns_zone.id))
        .filter(DnsRecord::id.is_in(&form.ids))
        .filter(DnsRecord::note.is_null())
        .get()
        .await?;

    let mut deleted = 0;
    let mut failure = None;
    for record in records {
        match actions::dns::delete_record(&dns_zone, client.as_ref(), &record).await {
            Ok(()) => {
                audit_deleted(&user, &dns_zone, &record).await;
                record.delete().await?;
                deleted += 1;
            }
            Err(error) => failure = Some(error),
        }
    }

    let status = match failure {
        Some(error) => format!("Deleted {deleted} records; some failed. {error}"),
        None => format!("Deleted {deleted} records."),
    };
    refreshed(&mut dns_zone, client.as_ref(), &status).await
}
