//! Matches a domain's host against the workspace's DNS zones, and judges the records already there.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use laravel::cache;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Serialize, Serializer};

use crate::jobs::SyncDnsInventory;
use crate::models::{DnsProvider, DnsRecord, DnsZone, Project, Server, User, can_use};
use crate::services::server;

/// How old a provider's cached zones or records may grow before the domain form refreshes them.
const STALE_MINUTES: i64 = 5;

/// What the zone already says about a host, which decides whether a record may be created.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsState {
    Missing,
    Matches,
    Wildcard,
    Conflict,
    ReadOnly,
}

/// The record types that decide where a name points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum AddressType {
    A,
    Aaaa,
    Cname,
}

impl AddressType {
    pub fn parse(record_type: &str) -> Option<Self> {
        match record_type {
            "A" => Some(Self::A),
            "AAAA" => Some(Self::Aaaa),
            "CNAME" => Some(Self::Cname),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AddressRecord {
    pub name: String,
    pub record_type: AddressType,
    pub content: String,
}

#[derive(Debug, Serialize)]
pub struct Assessment {
    pub state: DnsState,
    /// The records behind the state; for `Missing`, a wildcard the new record would override.
    pub records: Vec<AddressRecord>,
}

/// A zone as the domain form may see it: no credentials.
#[derive(Clone, Debug, Serialize)]
pub struct ZoneOption {
    pub id: u64,
    pub name: String,
    pub provider_name: String,
    #[serde(serialize_with = "kind_id")]
    pub provider_type: dns::Kind,
}

fn kind_id<S: Serializer>(kind: &dns::Kind, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(kind.id())
}

pub fn normalize(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// Whether `host` is the zone itself or a name under it, split at a dot.
pub fn zone_covers(zone: &str, host: &str) -> bool {
    let (zone, host) = (normalize(zone), normalize(host));
    host == zone || host.strip_suffix(&zone).is_some_and(|head| head.ends_with('.'))
}

/// The zones with the longest name covering `host`; two providers may both hold it.
pub fn longest_zones<'a>(zones: &'a [ZoneOption], host: &str) -> Vec<&'a ZoneOption> {
    let covering: Vec<&ZoneOption> = zones.iter().filter(|zone| zone_covers(&zone.name, host)).collect();
    let longest = covering.iter().map(|zone| normalize(&zone.name).len()).max();
    covering
        .into_iter()
        .filter(|zone| Some(normalize(&zone.name).len()) == longest)
        .collect()
}

pub fn assess(records: &[DnsRecord], zone: &str, host: &str, expected: Option<Ipv4Addr>) -> Assessment {
    let (zone, host) = (normalize(zone), normalize(host));
    let named = |name: &str| -> Vec<&DnsRecord> {
        records
            .iter()
            .filter(|record| normalize(&record.name) == name)
            .collect()
    };
    let addresses = |found: &[&DnsRecord]| -> Vec<AddressRecord> {
        found
            .iter()
            .filter_map(|record| {
                Some(AddressRecord {
                    name: record.name.clone(),
                    record_type: AddressType::parse(&record.record_type)?,
                    content: record.content.clone(),
                })
            })
            .collect()
    };
    let expected = expected.map(|ip| ip.to_string());
    let points_here = |found: &[AddressRecord]| {
        !found.is_empty()
            && found
                .iter()
                .all(|record| record.record_type == AddressType::A && expected.as_ref() == Some(&record.content))
    };

    let exact = named(&host);
    let found = addresses(&exact);
    if !found.is_empty() {
        let aliased = found.iter().all(|record| record.record_type == AddressType::Cname)
            && found
                .iter()
                .all(|record| points_here(&addresses(&named(&normalize(&record.content)))));
        let state = if points_here(&found) || aliased {
            DnsState::Matches
        } else if exact.iter().any(|record| record.note.is_some()) {
            DnsState::ReadOnly
        } else {
            DnsState::Conflict
        };
        return Assessment { state, records: found };
    }

    // A wildcard answers only for names that hold nothing and have no nearer existing parent.
    let mut parent = host.as_str();
    while exact.is_empty() && parent != zone {
        let Some((_, above)) = parent.split_once('.') else {
            break;
        };
        parent = above;
        let wildcard = addresses(&named(&format!("*.{parent}")));
        if !wildcard.is_empty() {
            let state = if points_here(&wildcard) {
                DnsState::Wildcard
            } else {
                DnsState::Missing
            };
            return Assessment {
                state,
                records: wildcard,
            };
        }
        let exists = records.iter().any(|record| {
            let name = normalize(&record.name);
            name == parent || name.ends_with(&format!(".{parent}"))
        });
        if exists {
            break;
        }
    }

    Assessment {
        state: DnsState::Missing,
        records: Vec::new(),
    }
}

/// The providers of the project's own workspace that `user` may use.
pub async fn providers(user: &User, project: &Project) -> laravel::Result<Vec<DnsProvider>> {
    let query = match project.workspace_id {
        Some(workspace) => DnsProvider::query().filter(DnsProvider::workspace_id.eq(workspace)),
        None => {
            DnsProvider::query().filter(DnsProvider::workspace_id.is_null() & DnsProvider::user_id.eq(project.user_id))
        }
    };
    let mut providers = query.order_by(DnsProvider::id.asc()).get().await?;
    providers.retain(|provider| can_use(user, provider.user_id, provider.workspace_id));
    Ok(providers)
}

/// The cached zones of those providers, by name.
pub async fn zones(providers: &[DnsProvider]) -> laravel::Result<Vec<ZoneOption>> {
    let ids: Vec<u64> = providers.iter().map(|provider| provider.id).collect();
    let cached = DnsZone::query()
        .filter(DnsZone::dns_provider_id.is_in(&ids))
        .order_by(DnsZone::name.asc())
        .get()
        .await?;
    Ok(cached
        .into_iter()
        .filter_map(|zone| {
            let provider = providers.iter().find(|provider| provider.id == zone.dns_provider_id)?;
            Some(ZoneOption {
                id: zone.id,
                name: zone.name,
                provider_name: provider.name.clone(),
                provider_type: dns::Kind::parse(&provider.provider_type)?,
            })
        })
        .collect())
}

/// An existing name in a cached zone, offered while the domain form's host is typed.
#[derive(Debug, Serialize)]
pub struct RecordSuggestion {
    pub zone_id: u64,
    pub name: String,
    pub record_type: AddressType,
    pub content: String,
    pub points_to_server: bool,
}

/// The addresses that reach `server`; an IPv6 is only known when it was stored literally.
pub fn server_addresses(server: &Server) -> Vec<IpAddr> {
    let ipv6 = [server.public_ip.as_deref(), Some(server.host.as_str())]
        .into_iter()
        .flatten()
        .filter_map(|value| value.trim().parse::<Ipv6Addr>().ok())
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .map(IpAddr::V6);
    server::public_ip::server_public_ip(server)
        .map(IpAddr::V4)
        .into_iter()
        .chain(ipv6)
        .collect()
}

/// One suggestion per zone and name, wildcards and `_service` labels left out. Names reaching
/// `addresses`, directly or through one CNAME, come first; then by name.
pub fn suggest(zones: &[ZoneOption], records: &[DnsRecord], addresses: &[IpAddr]) -> Vec<RecordSuggestion> {
    let here = |record: &DnsRecord| {
        record
            .content
            .trim()
            .parse()
            .is_ok_and(|ip: IpAddr| addresses.contains(&ip))
    };
    let targets_here: HashSet<String> = records
        .iter()
        .filter(|record| here(record))
        .map(|record| normalize(&record.name))
        .collect();
    let zone_names: HashMap<u64, String> = zones.iter().map(|zone| (zone.id, normalize(&zone.name))).collect();

    let mut found: BTreeMap<(String, u64), RecordSuggestion> = BTreeMap::new();
    for record in records {
        let Some(record_type) = AddressType::parse(&record.record_type) else {
            continue;
        };
        let name = normalize(&record.name);
        let listed = zone_names
            .get(&record.dns_zone_id)
            .is_some_and(|zone| zone_covers(zone, &name));
        if !listed || name.split('.').any(|label| label == "*" || label.starts_with('_')) {
            continue;
        }
        let points_to_server = match record_type {
            AddressType::Cname => targets_here.contains(&normalize(&record.content)),
            AddressType::A | AddressType::Aaaa => here(record),
        };
        let suggestion = RecordSuggestion {
            zone_id: record.dns_zone_id,
            name: name.clone(),
            record_type,
            content: record.content.clone(),
            points_to_server,
        };
        match found.entry((name, record.dns_zone_id)) {
            Entry::Vacant(entry) => {
                entry.insert(suggestion);
            }
            Entry::Occupied(mut entry) if points_to_server && !entry.get().points_to_server => {
                entry.insert(suggestion);
            }
            Entry::Occupied(_) => {}
        }
    }

    let mut suggestions: Vec<RecordSuggestion> = found.into_values().collect();
    // Stable, so names stay alphabetical within each half.
    suggestions.sort_by_key(|suggestion| !suggestion.points_to_server);
    suggestions
}

/// The cached address records of those zones.
pub async fn records(zones: &[ZoneOption]) -> laravel::Result<Vec<DnsRecord>> {
    let ids: Vec<u64> = zones.iter().map(|zone| zone.id).collect();
    Ok(DnsRecord::query()
        .filter(
            DnsRecord::dns_zone_id.is_in(&ids)
                & DnsRecord::record_type.is_in(&["A".to_string(), "AAAA".to_string(), "CNAME".to_string()]),
        )
        .order_by(DnsRecord::id.asc())
        .get()
        .await?)
}

/// Queues a re-read of every stale provider, at most once per provider per `STALE_MINUTES`, so a
/// failing provider is not retried on every opening. Returns whether anything is stale.
pub async fn refresh_stale(providers: &[DnsProvider]) -> laravel::Result<bool> {
    let cutoff: Timestamp = (laravel::now() - STALE_MINUTES.minutes()).into();
    let old = |at: Option<Timestamp>| at.is_none_or(|at| at < cutoff);
    let mut stale = false;
    for provider in providers {
        let zones = DnsZone::query()
            .filter(DnsZone::dns_provider_id.eq(provider.id))
            .get()
            .await?;
        if !old(provider.last_tested_at) && !zones.iter().any(|zone| old(zone.last_synced_at)) {
            continue;
        }
        stale = true;
        if cache::add(&format!("dns-inventory:{}", provider.id), true, STALE_MINUTES.minutes()).await? {
            SyncDnsInventory {
                dns_provider_id: provider.id,
            }
            .dispatch()
            .await?;
        }
    }
    Ok(stale)
}
