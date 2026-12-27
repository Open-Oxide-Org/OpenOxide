use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde::Serialize;

use crate::actions;
use crate::http::dto::services::ValidateServiceDomain;
use crate::models::{
    DnsProvider, DnsRecord, DnsZone, Server, ServerPolicy, Service, ServiceDomain, ServicePolicy, User,
};
use crate::services::dns::Dns;
use crate::services::domains;
use crate::services::domains::diagnostics::{DomainCheck, Target};
use crate::services::domains::dns::{Assessment, ZoneOption};
use crate::services::server;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const RECORD_MAX_AGE_SECONDS: i64 = 60;

#[derive(Serialize)]
pub struct DomainValidation {
    pub valid: bool,
    pub resolved_ips: Vec<String>,
    pub expected_ip: Option<String>,
    pub message: String,
    /// Something that works today but sends some visitors elsewhere.
    pub warning: Option<String>,
    pub checks: Vec<DomainCheck>,
    /// What the host's DNS zone holds, when the workspace manages one.
    pub dns: Option<DomainDns>,
    pub dns_error: Option<String>,
}

#[derive(Serialize)]
pub struct DomainDns {
    pub zone: ZoneOption,
    #[serde(flatten)]
    pub assessment: Assessment,
}

/// Checks that a host's DNS records point at the server that will serve the domain.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    gateway: Inject<Dns>,
    Valid(form): Valid<ValidateServiceDomain>,
) -> laravel::Result<Json<DomainValidation>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::view, &service).await?;

    let server = match form.server_id.or(service.server_id) {
        Some(id) => {
            let server = Server::query().find_or_fail(id).await?;
            user.authorize(ServerPolicy::view, &server).await?;
            Some(server)
        }
        None => None,
    };
    let expected = server.as_ref().and_then(server::public_ip::server_public_ip);
    let resolved = resolve(&form.host).await;
    let Some(project) = service.project.try_loaded() else {
        return Err(laravel::abort(404));
    };
    let providers = domains::dns::providers(&user, project).await?;
    let proxied = proxied_records(&providers, &form.host).await?;

    let mut validation = assess(&form.host, &resolved, expected, &proxied);
    if form.https {
        validation.checks = domains::diagnostics::diagnose(Target {
            host: &form.host,
            certificate_type: form.certificate_type,
            custom_entrypoint: form.custom_entrypoint.as_deref().is_some_and(|name| !name.is_empty()),
            server: server.as_ref(),
            origin: expected,
            resolved: &resolved,
            dns_valid: validation.valid,
            cloudflare: !resolved.is_empty() && resolved.iter().all(is_cloudflare),
        })
        .await;
    } else if let Some(server) = server.as_ref() {
        validation.checks = vec![domains::diagnostics::server_proxy_check(server).await];
    }
    let route = route_checks(&service, &form, server.is_some(), expected, &resolved).await?;
    validation.checks.extend(route);
    match zone_records(&providers, &gateway, &form.host, form.dns_zone_id, expected).await? {
        Some(Ok(dns)) => validation.dns = Some(dns),
        Some(Err(error)) => validation.dns_error = Some(error),
        None => {}
    }

    Ok(Json(validation))
}

/// Compares the port with the host's `www` pair, and asks the saved route whether an app answers.
async fn route_checks(
    service: &Service,
    form: &ValidateServiceDomain,
    has_server: bool,
    expected: Option<Ipv4Addr>,
    resolved: &[IpAddr],
) -> laravel::Result<Vec<DomainCheck>> {
    let Some(port) = form.port else {
        return Ok(Vec::new());
    };
    let path = form.path.as_deref().map(str::trim).filter(|path| !path.is_empty());
    let path = path.unwrap_or("/");
    let service_name = form.service_name.as_deref().filter(|name| !name.is_empty());
    let domains = ServiceDomain::query()
        .filter(ServiceDomain::service_id.eq(service.id))
        .get()
        .await?;
    let find = |host: &str| {
        domains
            .iter()
            .find(|domain| domain.host.eq_ignore_ascii_case(host) && domain.path == path)
    };

    let mut checks = Vec::new();
    let twin = find(&domains::diagnostics::www_twin(&form.host))
        .filter(|twin| twin.service_name.as_deref().filter(|name| !name.is_empty()) == service_name);
    if let Some(twin) = twin {
        checks.extend(domains::diagnostics::www_port_check(
            &form.host, port, &twin.host, twin.port,
        ));
    }

    let Some(saved) = find(&form.host) else {
        return Ok(checks);
    };
    if saved.port != port {
        checks.push(domains::diagnostics::unsaved_port_check(port, saved.port));
        return Ok(checks);
    }
    let address = domains::diagnostics::probe_address(has_server, expected, resolved);
    if let Some(ip) = address
        && saved.custom_entrypoint.is_none()
        && !domains::diagnostics::local_host(&saved.host)
    {
        let address = SocketAddr::new(ip, if saved.https { 443 } else { 80 });
        let answer = domains::diagnostics::request_status(address, &saved.host, &saved.path, saved.https).await;
        checks.push(domains::diagnostics::upstream_check(answer, saved.port));
    }
    Ok(checks)
}

/// Judges the host against the picked zone, or the only one that holds it, re-reading records that
/// have gone stale.
async fn zone_records(
    providers: &[DnsProvider],
    gateway: &Dns,
    host: &str,
    picked: Option<u64>,
    expected: Option<Ipv4Addr>,
) -> laravel::Result<Option<Result<DomainDns, String>>> {
    let zones = domains::dns::zones(providers).await?;
    let covering = domains::dns::longest_zones(&zones, host);
    let option = match picked {
        Some(id) => covering.into_iter().find(|zone| zone.id == id),
        None if covering.len() == 1 => covering.first().copied(),
        None => None,
    };
    let Some(option) = option.cloned() else {
        return Ok(None);
    };

    let mut zone = DnsZone::find_or_fail(option.id).await?;
    let fresh_after = (laravel::now() - RECORD_MAX_AGE_SECONDS.seconds()).into();
    if zone.last_synced_at.is_none_or(|at| at < fresh_after) {
        let Some(provider) = providers.iter().find(|provider| provider.id == zone.dns_provider_id) else {
            return Ok(None);
        };
        let synced = match gateway.client(provider) {
            Ok(client) => actions::dns::sync_records(&mut zone, client.as_ref()).await?,
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = synced {
            return Ok(Some(Err(format!("{}: {error}", provider.name))));
        }
    }
    let records = DnsRecord::query()
        .filter(DnsRecord::dns_zone_id.eq(zone.id))
        .get()
        .await?;

    Ok(Some(Ok(DomainDns {
        assessment: domains::dns::assess(&records, &zone.name, host, expected),
        zone: option,
    })))
}

/// The workspace's synced records that put `host` behind Cloudflare's proxy. A CNAME is followed
/// once, to the address records it names.
async fn proxied_records(providers: &[DnsProvider], host: &str) -> laravel::Result<Vec<DnsRecord>> {
    let host = domains::dns::normalize(host);
    let providers: Vec<u64> = providers.iter().map(|provider| provider.id).collect();
    let zones: Vec<u64> = DnsZone::query()
        .filter(DnsZone::dns_provider_id.is_in(&providers))
        .get()
        .await?
        .into_iter()
        .map(|zone| zone.id)
        .collect();
    let named = async |name: &str| {
        DnsRecord::query()
            .filter(DnsRecord::dns_zone_id.is_in(&zones))
            .filter(DnsRecord::name.eq(name))
            .filter(DnsRecord::record_type.is_in(["A", "AAAA", "CNAME"]))
            .get()
            .await
    };

    let mut records = named(&host).await?;
    if records.is_empty()
        && let Some((_, parent)) = host.split_once('.')
    {
        records = named(&format!("*.{parent}")).await?;
    }
    records.retain(|record| record.proxied);

    if let Some(alias) = records.iter().find(|record| record.record_type == "CNAME") {
        let targets = named(&alias.content.trim_end_matches('.').to_ascii_lowercase()).await?;
        if targets.iter().any(|record| record.record_type == "A") {
            records = targets;
        }
    }

    Ok(records)
}

async fn resolve(host: &str) -> Vec<IpAddr> {
    let lookup = tokio::time::timeout(LOOKUP_TIMEOUT, tokio::net::lookup_host((host, 80))).await;
    let mut ips: Vec<IpAddr> = match lookup {
        Ok(Ok(addresses)) => addresses.map(|address| address.ip()).collect(),
        _ => Vec::new(),
    };
    ips.sort();
    ips.dedup();
    ips
}

pub fn assess(host: &str, resolved: &[IpAddr], expected: Option<Ipv4Addr>, proxied: &[DnsRecord]) -> DomainValidation {
    let resolved_ips: Vec<String> = resolved.iter().map(IpAddr::to_string).collect();
    let expected_ip = expected.map(|ip| ip.to_string());
    let mut warning = None;

    let (valid, message) = if resolved.is_empty() {
        (false, format!("{host} does not resolve to any IP address yet."))
    } else if let Some(expected) = expected {
        if resolved.contains(&IpAddr::V4(expected)) {
            warning = extra_addresses(
                host,
                resolved
                    .iter()
                    .filter(|ip| **ip != IpAddr::V4(expected))
                    .map(IpAddr::to_string),
            );
            (true, format!("{host} resolves to {expected}, this server's public IP."))
        } else if resolved.iter().all(is_cloudflare) {
            let expected = expected.to_string();
            let origins = proxied
                .iter()
                .filter(|record| record.record_type != "CNAME")
                .map(|record| record.content.clone());
            if proxied.iter().any(|record| record.content == expected) {
                warning = extra_addresses(host, origins.filter(|origin| *origin != expected));
            }
            assess_proxied(host, &expected, proxied)
        } else {
            (
                false,
                format!(
                    "{host} resolves to {}, but this server's public IP is {expected}.",
                    resolved_ips.join(", ")
                ),
            )
        }
    } else {
        (
            false,
            format!(
                "{host} resolves to {}, but this server's public IP is unknown. Set OPENOXIDE_PUBLIC_IP or use a server with a public IPv4 host.",
                resolved_ips.join(", ")
            ),
        )
    };

    DomainValidation {
        valid,
        resolved_ips,
        expected_ip,
        message,
        warning,
        checks: Vec::new(),
        dns: None,
        dns_error: None,
    }
}

fn extra_addresses(host: &str, others: impl Iterator<Item = String>) -> Option<String> {
    let others: Vec<String> = others.collect();
    (!others.is_empty()).then(|| {
        format!(
            "{host} also points to {}. Some visitors, and Let's Encrypt, may reach another server; remove any A or AAAA record that is not this server's.",
            others.join(", ")
        )
    })
}

/// Cloudflare answers for a proxied host, so the origin is read from the workspace's records instead.
fn assess_proxied(host: &str, expected: &str, records: &[DnsRecord]) -> (bool, String) {
    if records.is_empty() {
        return (
            false,
            format!(
                "{host} resolves to Cloudflare's proxy. Sync its zone under DNS Providers so the address behind it can be checked against {expected}."
            ),
        );
    }

    let origins: Vec<&str> = records
        .iter()
        .filter(|record| record.record_type == "A")
        .map(|record| record.content.as_str())
        .collect();
    if origins.is_empty() {
        (
            true,
            format!("{host} is proxied through Cloudflare. The address behind the proxy could not be checked."),
        )
    } else if origins.contains(&expected) {
        (
            true,
            format!("{host} is proxied through Cloudflare to {expected}, this server's public IP."),
        )
    } else {
        (
            false,
            format!(
                "{host} is proxied through Cloudflare to {}, but this server's public IP is {expected}.",
                origins.join(", ")
            ),
        )
    }
}

/// Cloudflare's published proxy ranges (cloudflare.com/ips).
fn is_cloudflare(ip: &IpAddr) -> bool {
    const V4: [([u8; 4], u32); 15] = [
        ([173, 245, 48, 0], 20),
        ([103, 21, 244, 0], 22),
        ([103, 22, 200, 0], 22),
        ([103, 31, 4, 0], 22),
        ([141, 101, 64, 0], 18),
        ([108, 162, 192, 0], 18),
        ([190, 93, 240, 0], 20),
        ([188, 114, 96, 0], 20),
        ([197, 234, 240, 0], 22),
        ([198, 41, 128, 0], 17),
        ([162, 158, 0, 0], 15),
        ([104, 16, 0, 0], 13),
        ([104, 24, 0, 0], 14),
        ([172, 64, 0, 0], 13),
        ([131, 0, 72, 0], 22),
    ];
    // The first 32 bits and prefix length of each IPv6 range...
    const V6: [(u32, u32); 7] = [
        (0x2400_cb00, 32),
        (0x2606_4700, 32),
        (0x2803_f800, 32),
        (0x2405_b500, 32),
        (0x2405_8100, 32),
        (0x2a06_98c0, 29),
        (0x2c0f_f248, 32),
    ];
    let within = |ip: u32, network: u32, length: u32| (ip ^ network) >> (32 - length) == 0;

    match ip {
        IpAddr::V4(ip) => V4
            .iter()
            .any(|(network, length)| within(ip.to_bits(), u32::from_be_bytes(*network), *length)),
        IpAddr::V6(ip) => V6
            .iter()
            .any(|(network, length)| within((ip.to_bits() >> 96) as u32, *network, *length)),
    }
}
