use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::actions;
use crate::http::handlers::projects::service_domain_zones::{DomainZones, ProviderError};
use crate::models::{Service, ServicePolicy, User};
use crate::services::dns::Dns;
use crate::services::domains;

/// Re-reads the zone list of every provider in the service's workspace.
pub async fn store(
    Authenticated(user): Authenticated<User>,
    service: Service,
    gateway: Inject<Dns>,
) -> laravel::Result<Json<DomainZones>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;
    let Some(project) = service.project.try_loaded() else {
        return Err(laravel::abort(404));
    };
    let mut providers = domains::dns::providers(&user, project).await?;

    let mut errors = Vec::new();
    for provider in &mut providers {
        let synced = match gateway.client(provider) {
            Ok(client) => actions::dns::sync_zones(provider, client.as_ref()).await?,
            Err(error) => Err(error.to_string()),
        };
        if let Err(message) = synced {
            errors.push(ProviderError {
                provider_name: provider.name.clone(),
                message,
            });
        }
    }

    let mut zones = DomainZones::of(&providers, &service, errors).await?;
    // The zone list is fresh now; their records are read in the background.
    zones.refreshing = domains::dns::refresh_stale(&providers).await?;

    Ok(Json(zones))
}
