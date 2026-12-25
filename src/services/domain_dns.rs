//! Matches a domain's host against the workspace's DNS zones, and judges the records already there.

use std::net::Ipv4Addr;

use serde::{Serialize, Serializer};

use crate::models::{DnsProvider, DnsRecord, DnsZone, Project, User, can_use};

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
