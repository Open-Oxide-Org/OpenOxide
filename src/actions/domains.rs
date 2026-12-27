//! A service's domains. Callers authorize the service first; it must have its project loaded.

use laravel::model::{create, update};
use laravel::validation::invalid;

use crate::actions;
use crate::events::AuditRecorded;
use crate::http::dto::services::SaveServiceDomain;
use crate::jobs::SyncRoutes;
use crate::models::{AuditChange, CertificateType, Server, Service, ServiceDomain, User};
use crate::services::dns::Dns;
use crate::services::routing::{valid_path, valid_reference};
use crate::services::server;

pub struct SavedDomain {
    pub domain: ServiceDomain,
    /// What happened to the host's DNS record, when a zone was picked.
    pub dns_note: Option<String>,
}

/// Applies a domain change to the proxy without waiting for the next deployment.
pub(crate) async fn sync_routes(service: &Service) -> laravel::Result<()> {
    if let Some(server_id) = service.server_id {
        SyncRoutes {
            service_id: service.id,
            server_id,
        }
        .dispatch()
        .await?;
    }
    Ok(())
}

/// Creates the host's DNS record before the domain is saved, so a failure leaves nothing half done.
async fn point_dns(
    user: &User,
    service: &Service,
    form: &SaveServiceDomain,
    gateway: &Dns,
) -> laravel::Result<Option<String>> {
    let Some(zone_id) = form.dns_zone_id else {
        return Ok(None);
    };
    let Some(project) = service.project.try_loaded() else {
        return Err(laravel::abort(404));
    };
    let server = match service.server_id {
        Some(id) => Server::find(id).await?,
        None => None,
    };
    let ip = server.as_ref().and_then(server::public_ip::server_public_ip);
    actions::dns::point_host(user, project, gateway, zone_id, &form.host, ip).await
}

struct DomainRouting {
    path: String,
    internal_path: Option<String>,
    strip_path: bool,
    certificate_type: CertificateType,
    custom_cert_resolver: Option<String>,
    custom_entrypoint: Option<String>,
    middlewares: Option<String>,
}

/// Two routers with the same rule leave Traefik to pick one, so a new domain could take over a host
/// that another service already serves.
async fn ensure_route_free(service: &Service, host: &str, path: &str, own: Option<u64>) -> laravel::Result<()> {
    let same_path = ServiceDomain::query()
        .filter(ServiceDomain::path.eq(path))
        .get()
        .await?;
    for domain in same_path
        .into_iter()
        .filter(|domain| Some(domain.id) != own && domain.host.eq_ignore_ascii_case(host))
    {
        let owner = Service::find(domain.service_id).await?;
        if owner.is_some_and(|owner| owner.server_id == service.server_id) {
            invalid!(host => "Another domain on this server already routes this host and path.");
        }
    }

    Ok(())
}

fn domain_routing(form: &SaveServiceDomain) -> laravel::Result<DomainRouting> {
    let filled = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };

    let path = match form.path.trim() {
        "" => "/",
        path => path,
    };
    if !valid_path(path) {
        invalid!(path => "Start the path with / and leave out spaces, quotes and backticks.");
    }
    let internal_path = filled(&form.internal_path).filter(|path| path != "/");
    if internal_path.as_deref().is_some_and(|path| !valid_path(path)) {
        invalid!(internal_path => "Start the internal path with / and leave out spaces, quotes and backticks.");
    }
    if form.strip_path && path == "/" {
        invalid!(strip_path => "Set a path other than / to strip it.");
    }

    let certificate_type = form.certificate_type;
    let custom = certificate_type == CertificateType::Custom;
    let custom_cert_resolver = filled(&form.custom_cert_resolver).filter(|_| custom);
    if form.https && custom && custom_cert_resolver.is_none() {
        invalid!(custom_cert_resolver => "Name the resolver from your Traefik configuration.");
    }
    if custom_cert_resolver
        .as_deref()
        .is_some_and(|name| !valid_reference(name))
    {
        invalid!(custom_cert_resolver => "Use letters, numbers, dots, dashes and underscores.");
    }
    let custom_entrypoint = filled(&form.custom_entrypoint);
    if custom_entrypoint.as_deref().is_some_and(|name| !valid_reference(name)) {
        invalid!(custom_entrypoint => "Use letters, numbers, dots, dashes and underscores.");
    }
    let middlewares: Vec<&str> = form
        .middlewares
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    if !middlewares.iter().all(|name| valid_reference(name)) {
        invalid!(middlewares => "Use middleware references such as auth@file.");
    }

    Ok(DomainRouting {
        path: path.to_string(),
        internal_path,
        strip_path: form.strip_path,
        certificate_type,
        custom_cert_resolver,
        custom_entrypoint,
        middlewares: (!middlewares.is_empty()).then(|| middlewares.join(",")),
    })
}

fn check_port(port: i32) -> laravel::Result<()> {
    if !(1..=65535).contains(&port) {
        invalid!(port => "Port must be between 1 and 65535.");
    }
    Ok(())
}

pub async fn create(
    user: &User,
    service: &Service,
    gateway: &Dns,
    form: &SaveServiceDomain,
) -> laravel::Result<SavedDomain> {
    let host = form.host.as_str();
    check_port(form.port)?;
    let routing = domain_routing(form)?;
    ensure_route_free(service, host, &routing.path, None).await?;
    // Boxed so its state is not held in the caller's future, which tests poll on a small stack.
    let dns_note = Box::pin(point_dns(user, service, form, gateway)).await?;

    let domain = create!(ServiceDomain {
        service_id: service.id,
        host: host,
        path: &routing.path,
        port: form.port,
        https: form.https,
        certificate_type: routing.certificate_type,
        strip_path: routing.strip_path,
        internal_path: routing.internal_path.as_deref(),
        custom_cert_resolver: routing.custom_cert_resolver.as_deref(),
        custom_entrypoint: routing.custom_entrypoint.as_deref(),
        middlewares: routing.middlewares.as_deref(),
        service_name: form.service_name.as_deref(),
    })
    .await?;
    sync_routes(service).await?;

    AuditRecorded::emit(
        user,
        "service.domain_added",
        "deployments",
        "service",
        Some(&service.name),
        Some(host),
    )
    .await;

    Ok(SavedDomain { domain, dns_note })
}

pub async fn update(
    user: &User,
    service: &Service,
    gateway: &Dns,
    mut domain: ServiceDomain,
    form: &SaveServiceDomain,
) -> laravel::Result<SavedDomain> {
    let host = form.host.clone();
    check_port(form.port)?;
    let routing = domain_routing(form)?;
    ensure_route_free(service, &host, &routing.path, Some(domain.id)).await?;
    // Boxed so its state is not held in the caller's future, which tests poll on a small stack.
    let dns_note = Box::pin(point_dns(user, service, form, gateway)).await?;

    let before = domain.clone();
    update!(domain {
        host: &host,
        path: &routing.path,
        port: form.port,
        https: form.https,
        certificate_type: routing.certificate_type,
        strip_path: routing.strip_path,
        internal_path: routing.internal_path.as_deref(),
        custom_cert_resolver: routing.custom_cert_resolver.as_deref(),
        custom_entrypoint: routing.custom_entrypoint.as_deref(),
        middlewares: routing.middlewares.as_deref(),
        service_name: form.service_name.as_deref(),
    })
    .await?;
    sync_routes(service).await?;

    AuditRecorded::emit_changed(
        user,
        "service.domain_updated",
        "deployments",
        "service_domain",
        Some(&host),
        None,
        AuditChange::between(&before, &domain).await,
    )
    .await;

    Ok(SavedDomain { domain, dns_note })
}

pub async fn delete(user: &User, service: &Service, domain: ServiceDomain) -> laravel::Result<()> {
    let host = domain.host.clone();
    domain.delete().await?;
    sync_routes(service).await?;

    AuditRecorded::emit(
        user,
        "service.domain_deleted",
        "deployments",
        "service_domain",
        Some(&host),
        None,
    )
    .await;

    Ok(())
}
