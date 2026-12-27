use std::collections::HashMap;
use std::net::Ipv4Addr;

use laravel::db;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;
use serde_json::json;

use crate::events::AuditRecorded;
use crate::models::{DnsProvider, DnsProviderPolicy, DnsRecord, DnsZone, Project, User};
use crate::services::dns::Dns;
use crate::services::domains;
use crate::services::domains::dns::DnsState;

/// Creates a record at the provider and audits it. The local cache is not refreshed.
pub async fn create_record(
    user: &User,
    zone: &DnsZone,
    client: &dyn dns::Provider,
    record: &dns::RecordInput,
) -> Result<(), String> {
    client
        .create_record(&zone.zone_id, record)
        .await
        .map_err(|error| error.to_string())?;

    let details = json!({
        "zone": zone.name,
        "type": record.record_type,
        "content": record.content,
        "ttl": record.ttl,
        "proxied": record.proxied,
    });
    AuditRecorded::emit(
        user,
        "dns.record_created",
        "infrastructure",
        "dns_record",
        Some(&record.name),
        Some(&details.to_string()),
    )
    .await;

    Ok(())
}

/// A record the provider no longer lists counts as deleted, whatever the delete call answered.
pub async fn delete_record(zone: &DnsZone, client: &dyn dns::Provider, record: &DnsRecord) -> Result<(), String> {
    let Err(error) = client.delete_record(&zone.zone_id, &record.provider_record_id).await else {
        return Ok(());
    };
    match client.list_records(&zone.zone_id).await {
        Ok(listed) if !listed.iter().any(|other| other.id == record.provider_record_id) => {
            tracing::warn!(%error, zone = zone.id, "the DNS record was already gone at the provider");
            Ok(())
        }
        _ => Err(error.to_string()),
    }
}

/// Makes `host` reach `ip` through the chosen zone. A record is only ever added where the name has
/// none, so anything already there is left alone or refused. Returns a note when one was created.
pub async fn point_host(
    user: &User,
    project: &Project,
    gateway: &Dns,
    zone_id: u64,
    host: &str,
    ip: Option<Ipv4Addr>,
) -> laravel::Result<Option<String>> {
    let providers = domains::dns::providers(user, project).await?;
    let zones = domains::dns::zones(&providers).await?;
    let Some(option) = domains::dns::longest_zones(&zones, host)
        .into_iter()
        .find(|zone| zone.id == zone_id)
    else {
        invalid!(dns_zone_id => format!("{host} does not belong to the selected DNS zone."));
    };
    let Some(ip) = ip else {
        invalid!(dns_zone_id => "This server has no public IPv4, so no DNS record can be created.");
    };

    let mut zone = DnsZone::find_or_fail(option.id).await?;
    let provider = DnsProvider::find_or_fail(zone.dns_provider_id).await?;
    user.authorize(DnsProviderPolicy::update, &provider).await?;
    let client = match gateway.client(&provider) {
        Ok(client) => client,
        Err(error) => invalid!(dns_zone_id => error.to_string()),
    };
    // Providers differ on what a second create does, so the records are read live first.
    if let Err(error) = sync_records(&mut zone, client.as_ref()).await? {
        invalid!(dns_zone_id => format!("Could not read the records at {}: {error}", provider.name));
    }
    let records = DnsRecord::query()
        .filter(DnsRecord::dns_zone_id.eq(zone.id))
        .get()
        .await?;

    match domains::dns::assess(&records, &zone.name, host, Some(ip)).state {
        DnsState::Matches | DnsState::Wildcard => return Ok(None),
        DnsState::Conflict => {
            invalid!(dns_zone_id => format!(
                "{host} already has a DNS record pointing elsewhere. It was not changed; leave Create DNS record unchecked to save the domain anyway."
            ))
        }
        DnsState::ReadOnly => {
            invalid!(dns_zone_id => format!(
                "The record for {host} is managed in the provider console. Leave Create DNS record unchecked to save the domain anyway."
            ))
        }
        DnsState::Missing => {}
    }

    let record = dns::RecordInput {
        record_type: "A".to_string(),
        name: domains::dns::normalize(host),
        content: ip.to_string(),
        ttl: None,
        proxied: false,
    };
    if let Err(error) = create_record(user, &zone, client.as_ref(), &record).await {
        invalid!(dns_zone_id => format!("Could not create the DNS record at {}: {error}", provider.name));
    }
    // The record exists either way; a stale cache is corrected by the next sync.
    let _ = sync_records(&mut zone, client.as_ref()).await?;

    Ok(Some(format!(
        "Created A record {} → {ip} at {}. If it doesn't resolve soon, check the domain's nameservers point there.",
        record.name, provider.name
    )))
}

/// Mirrors the provider's zones locally and returns how many there are.
pub async fn sync_zones(
    provider: &mut DnsProvider,
    client: &dyn dns::Provider,
) -> laravel::Result<Result<usize, String>> {
    let listed = client.list_zones().await;
    // Listing zones needs working credentials, so it doubles as a connection test.
    let status = if listed.is_ok() { "succeeded" } else { "failed" };
    update!(provider {
        last_test_status: Some(status.to_string()),
        last_tested_at: Some(laravel::now()),
    })
    .await?;
    let remote = match listed {
        Ok(zones) => zones,
        Err(error) => return Ok(Err(error.to_string())),
    };
    let count = remote.len();
    db::transaction(async |_| {
        let mut cached: HashMap<String, DnsZone> = DnsZone::query()
            .filter(DnsZone::dns_provider_id.eq(provider.id))
            .get()
            .await?
            .into_iter()
            .map(|zone| (zone.zone_id.clone(), zone))
            .collect();

        for zone in &remote {
            match cached.remove(&zone.id) {
                Some(existing) if existing.name == zone.name => {}
                Some(mut existing) => update!(existing { name: &zone.name }).await?,
                None => {
                    create!(DnsZone {
                        dns_provider_id: provider.id,
                        zone_id: &zone.id,
                        name: &zone.name,
                    })
                    .await?;
                }
            }
        }
        let gone: Vec<u64> = cached.into_values().map(|zone| zone.id).collect();
        if !gone.is_empty() {
            DnsZone::query().filter(DnsZone::id.is_in(&gone)).delete().await?;
        }
        Ok(())
    })
    .await?;

    Ok(Ok(count))
}

/// Mirrors a zone's records locally and returns how many there are.
pub async fn sync_records(zone: &mut DnsZone, client: &dyn dns::Provider) -> laravel::Result<Result<usize, String>> {
    let remote = match client.list_records(&zone.zone_id).await {
        Ok(records) => records,
        Err(error) => return Ok(Err(error.to_string())),
    };
    let count = remote.len();
    db::transaction(async |_| {
        let mut cached: HashMap<String, DnsRecord> = DnsRecord::query()
            .filter(DnsRecord::dns_zone_id.eq(zone.id))
            .get()
            .await?
            .into_iter()
            .map(|record| (record.provider_record_id.clone(), record))
            .collect();

        for record in &remote {
            let proxied = record.proxied.unwrap_or(false);
            let ttl = i64::from(record.ttl);
            match cached.remove(&record.id) {
                Some(existing)
                    if existing.name == record.name
                        && existing.record_type == record.record_type
                        && existing.content == record.content
                        && existing.ttl == ttl
                        && existing.proxied == proxied
                        && existing.note == record.note => {}
                Some(mut existing) => {
                    update!(existing {
                        name: &record.name,
                        record_type: &record.record_type,
                        content: &record.content,
                        ttl: ttl,
                        proxied: proxied,
                        note: record.note.clone(),
                    })
                    .await?;
                }
                None => {
                    create!(DnsRecord {
                        dns_zone_id: zone.id,
                        provider_record_id: &record.id,
                        name: &record.name,
                        record_type: &record.record_type,
                        content: &record.content,
                        ttl: ttl,
                        proxied: proxied,
                        note: record.note.clone(),
                    })
                    .await?;
                }
            }
        }
        let gone: Vec<u64> = cached.into_values().map(|record| record.id).collect();
        if !gone.is_empty() {
            DnsRecord::query().filter(DnsRecord::id.is_in(&gone)).delete().await?;
        }
        update!(zone {
            last_synced_at: Some(laravel::now())
        })
        .await
    })
    .await?;

    Ok(Ok(count))
}
