use std::net::SocketAddr;

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde::Serialize;
use tokio::task::JoinSet;

use crate::models::{Server, Service, ServiceDomain, ServicePolicy, User};
use crate::services::domains::diagnostics::{self, SslState};
use crate::services::server;

/// How long after a save a missing certificate counts as still being issued.
const ISSUANCE_MINUTES: i64 = 2;

#[derive(Serialize)]
pub struct DomainCertificate {
    pub domain_id: u64,
    pub state: SslState,
    pub message: String,
}

#[derive(Serialize)]
pub struct DomainCertificates {
    pub certificates: Vec<DomainCertificate>,
}

/// What the server is serving for each of the service's HTTPS domains.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    service: Service,
) -> laravel::Result<Json<DomainCertificates>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::view, &service).await?;

    let server = match service.server_id {
        Some(id) => Server::find(id).await?,
        None => None,
    };
    let origin = server.as_ref().and_then(server::public_ip::server_public_ip);
    let domains = ServiceDomain::query()
        .filter(ServiceDomain::service_id.eq(service.id))
        .get()
        .await?;
    let Some(ip) = diagnostics::probe_address(server.is_some(), origin, &[]) else {
        return Ok(Json(DomainCertificates {
            certificates: Vec::new(),
        }));
    };

    let fresh_after = (laravel::now() - ISSUANCE_MINUTES.minutes()).into();
    let mut probes = JoinSet::new();
    for domain in domains {
        if !domain.https || domain.custom_entrypoint.is_some() || diagnostics::local_host(&domain.host) {
            continue;
        }
        let fresh = domain.updated_at >= fresh_after;
        probes.spawn(async move {
            let served = diagnostics::probe(SocketAddr::new(ip, 443), &domain.host).await;
            let (state, message) = diagnostics::ssl_state(&served, domain.certificate_type, fresh);
            DomainCertificate {
                domain_id: domain.id,
                state,
                message,
            }
        });
    }

    Ok(Json(DomainCertificates {
        certificates: probes.join_all().await,
    }))
}
