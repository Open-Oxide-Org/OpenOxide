use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde::Serialize;

use crate::models::{DnsProvider, Service, ServicePolicy, User};
use crate::services::domain_dns::{self, ZoneOption};

#[derive(Serialize)]
pub struct DomainZones {
    pub zones: Vec<ZoneOption>,
    pub has_providers: bool,
    /// Providers that could not be read; the others' zones are still listed.
    pub errors: Vec<ProviderError>,
}

#[derive(Serialize)]
pub struct ProviderError {
    pub provider_name: String,
    pub message: String,
}

impl DomainZones {
    pub(crate) async fn of(providers: &[DnsProvider], errors: Vec<ProviderError>) -> laravel::Result<Self> {
        Ok(Self {
            zones: domain_dns::zones(providers).await?,
            has_providers: !providers.is_empty(),
            errors,
        })
    }
}

/// The cached zones a domain on this service may be made in.
pub async fn index(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Json<DomainZones>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::view, &service).await?;
    let Some(project) = service.project.try_loaded() else {
        return Err(laravel::abort(404));
    };
    let providers = domain_dns::providers(&user, project).await?;

    Ok(Json(DomainZones::of(&providers, Vec::new()).await?))
}
