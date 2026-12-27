use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;
use serde::Serialize;

use crate::models::{DnsProvider, Server, Service, ServicePolicy, User};
use crate::services::domains;
use crate::services::domains::dns::{RecordSuggestion, ZoneOption};

#[derive(Serialize)]
pub struct DomainZones {
    pub zones: Vec<ZoneOption>,
    /// Existing names, those reaching this service's server first.
    pub records: Vec<RecordSuggestion>,
    /// The cache is stale and is being re-read in the background.
    pub refreshing: bool,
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
    pub(crate) async fn of(
        providers: &[DnsProvider],
        service: &Service,
        errors: Vec<ProviderError>,
    ) -> laravel::Result<Self> {
        let zones = domains::dns::zones(providers).await?;
        let server = match service.server_id {
            Some(id) => Server::find(id).await?,
            None => None,
        };
        let addresses = server.as_ref().map(domains::dns::server_addresses).unwrap_or_default();
        let records = domains::dns::records(&zones).await?;

        Ok(Self {
            records: domains::dns::suggest(&zones, &records, &addresses),
            refreshing: false,
            zones,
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
    let providers = domains::dns::providers(&user, project).await?;

    let mut zones = DomainZones::of(&providers, &service, Vec::new()).await?;
    // With nothing cached the form reads the zone list itself; a second reader would race it.
    if !zones.zones.is_empty() {
        zones.refreshing = domains::dns::refresh_stale(&providers).await?;
    }

    Ok(Json(zones))
}
