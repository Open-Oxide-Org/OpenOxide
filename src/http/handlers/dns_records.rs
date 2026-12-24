use laravel::auth::Authenticated;
use laravel::prelude::*;
use laravel::validation::invalid;
use serde_json::json;

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::dns::SaveDnsRecord;
use crate::models::{AuditChange, DnsProvider, DnsProviderPolicy, DnsRecord, DnsZone, User};
use crate::services::dns::Dns;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    mut dns_zone: DnsZone,
    gateway: Inject<Dns>,
    Valid(form): Valid<SaveDnsRecord>,
) -> laravel::Result<Redirect> {
    let (provider, client) = client(&user, &dns_zone, &gateway).await?;
    let record = input(&provider, &dns_zone, &form)?;

    if let Err(error) = client.create_record(&dns_zone.zone_id, &record).await {
        invalid!(content => error.to_string());
    }

    let details = json!({
        "zone": dns_zone.name,
        "type": record.record_type,
        "content": record.content,
        "ttl": record.ttl,
        "proxied": record.proxied,
    });
    AuditRecorded::emit(
        &user,
        "dns.record_created",
        "infrastructure",
        "dns_record",
        Some(&record.name),
        Some(&details.to_string()),
    )
    .await;

    refreshed(&mut dns_zone, client.as_ref(), "DNS record created.").await
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    dns_record: DnsRecord,
    gateway: Inject<Dns>,
    Valid(form): Valid<SaveDnsRecord>,
) -> laravel::Result<Redirect> {
    let mut zone = DnsZone::find_or_fail(dns_record.dns_zone_id).await?;
    let (provider, client) = client(&user, &zone, &gateway).await?;
    ensure_editable(&dns_record)?;
    let record = input(&provider, &zone, &form)?;

    let updated = client
        .update_record(&zone.zone_id, &dns_record.provider_record_id, &record)
        .await;
    if let Err(error) = updated {
        invalid!(content => error.to_string());
    }

    audit_updated(&user, &provider, &zone, &dns_record, &record).await;

    refreshed(&mut zone, client.as_ref(), "DNS record updated.").await
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    dns_record: DnsRecord,
    gateway: Inject<Dns>,
) -> laravel::Result<Redirect> {
    let mut zone = DnsZone::find_or_fail(dns_record.dns_zone_id).await?;
    let (_, client) = client(&user, &zone, &gateway).await?;
    ensure_editable(&dns_record)?;

    if let Err(error) = client
        .delete_record(&zone.zone_id, &dns_record.provider_record_id)
        .await
    {
        return Ok(Redirect::back().with("status", format!("Delete failed. {error}")));
    }
    audit_deleted(&user, &zone, &dns_record).await;
    dns_record.delete().await?;

    refreshed(&mut zone, client.as_ref(), "DNS record deleted.").await
}

/// Compares with what was sent, so the event does not depend on the list being read back.
async fn audit_updated(
    user: &User,
    provider: &DnsProvider,
    zone: &DnsZone,
    before: &DnsRecord,
    sent: &dns::RecordInput,
) {
    let mut after = before.clone();
    after.name.clone_from(&sent.name);
    after.record_type.clone_from(&sent.record_type);
    after.content.clone_from(&sent.content);
    after.proxied = sent.proxied;
    // Cloudflare spells Auto as 1.
    let cloudflare = dns::Kind::parse(&provider.provider_type) == Some(dns::Kind::Cloudflare);
    after.ttl = sent
        .ttl
        .map(i64::from)
        .unwrap_or(if cloudflare { 1 } else { before.ttl });

    let mut changes = AuditChange::between(before, &after).await;
    if sent.ttl.is_none() && !cloudflare {
        changes.push(AuditChange::Recorded {
            field: "ttl".to_string(),
            old: json!(before.ttl),
            new: json!("provider default"),
        });
    }
    AuditRecorded::emit_changed(
        user,
        "dns.record_updated",
        "infrastructure",
        "dns_record",
        Some(&after.name),
        Some(&json!({ "zone": zone.name, "type": after.record_type }).to_string()),
        changes,
    )
    .await;
}

pub(crate) async fn audit_deleted(user: &User, zone: &DnsZone, record: &DnsRecord) {
    let details = json!({ "zone": zone.name, "type": record.record_type, "content": record.content });
    AuditRecorded::emit(
        user,
        "dns.record_deleted",
        "infrastructure",
        "dns_record",
        Some(&record.name),
        Some(&details.to_string()),
    )
    .await;
}

fn ensure_editable(record: &DnsRecord) -> laravel::Result<()> {
    if record.note.is_some() {
        invalid!(content => "This record can only be changed in the provider's console.");
    }

    Ok(())
}

pub(crate) async fn client(
    user: &User,
    zone: &DnsZone,
    gateway: &Dns,
) -> laravel::Result<(DnsProvider, Box<dyn dns::Provider>)> {
    let provider = DnsProvider::find_or_fail(zone.dns_provider_id).await?;
    user.authorize(DnsProviderPolicy::update, &provider).await?;

    match gateway.client(&provider) {
        Ok(client) => Ok((provider, client)),
        Err(error) => invalid!(content => error.to_string()),
    }
}

fn input(provider: &DnsProvider, zone: &DnsZone, form: &SaveDnsRecord) -> laravel::Result<dns::RecordInput> {
    let kind = dns::Kind::parse(&provider.provider_type);
    let supported = kind.map_or(&[][..], dns::Kind::record_types);
    if !supported.contains(&form.record_type.as_str()) {
        invalid!(record_type => "This provider does not support that record type.");
    }
    let cloudflare = kind == Some(dns::Kind::Cloudflare);
    let proxied =
        cloudflare && matches!(form.record_type.as_str(), "A" | "AAAA" | "CNAME") && form.proxied.unwrap_or(false);
    // Cloudflare spells Auto as a TTL of 1, which its cached records carry back.
    let ttl = form
        .ttl
        .filter(|ttl| *ttl > 0 && !proxied && !(cloudflare && *ttl == 1));
    if let (Some(kind), Some(ttl)) = (kind, ttl) {
        let (min, max) = kind.ttl_range();
        if ttl < min {
            invalid!(ttl => format!("The minimum TTL for this provider is {min} seconds."));
        }
        if max.is_some_and(|max| ttl > max) {
            invalid!(ttl => format!("The maximum TTL for this provider is {} seconds.", max.unwrap_or_default()));
        }
    }

    let typed = form.name.trim().trim_end_matches('.');
    let (lower, apex) = (typed.to_ascii_lowercase(), zone.name.to_ascii_lowercase());
    let name = if typed.is_empty() || typed == "@" || lower == apex {
        zone.name.clone()
    } else if lower.ends_with(&format!(".{apex}")) {
        typed.to_string()
    } else {
        format!("{typed}.{}", zone.name)
    };

    Ok(dns::RecordInput {
        record_type: form.record_type.clone(),
        name,
        content: form.content.trim().to_string(),
        ttl,
        proxied,
    })
}

/// Providers rewrite ids and values, so the cache is re-read after every change.
pub(crate) async fn refreshed(zone: &mut DnsZone, client: &dyn dns::Provider, done: &str) -> laravel::Result<Redirect> {
    let status = match actions::dns::sync_records(zone, client).await? {
        Ok(_) => done.to_string(),
        Err(error) => format!("{done} Refreshing the list failed. {error}"),
    };

    Ok(Redirect::back().with("status", status))
}
