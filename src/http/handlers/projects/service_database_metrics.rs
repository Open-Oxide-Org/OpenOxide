//! Recorded database metrics of one service: numbers only, so viewing the service is enough.

use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::database_metrics::DatabaseMetricsResponse;
use crate::http::dto::servers::MetricsQuery;
use crate::models::{MetricRange, Server, Service, ServicePolicy, User};
use crate::services::agent::AgentRegistry;
use crate::services::agent::database_metrics::{self, Asked};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    service: Service,
    Query(query): Query<MetricsQuery>,
) -> laravel::Result<Json<DatabaseMetricsResponse>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::view, &service).await?;

    let range = query.range.unwrap_or(MetricRange::Hour);
    let server = match service.server_id {
        Some(id) => Server::find(id).await?,
        None => None,
    };
    let asked = match &server {
        Some(server) => database_metrics::history(&registry, server, service.id, range).await,
        None => Asked::Unsupported,
    };
    let (available, supported, containers) = match asked {
        Asked::Answered(containers) => (true, true, containers),
        Asked::Unsupported => (true, false, Vec::new()),
        Asked::Unreachable | Asked::Gone => (false, true, Vec::new()),
    };
    Ok(Json(DatabaseMetricsResponse {
        range,
        available,
        supported,
        containers,
    }))
}
