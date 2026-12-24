//! Active and slowest queries of one of a service's database containers. Query text is the
//! database's data even with its values removed, so it takes the right to manage the service.

use host_runner::db_metrics::owner_id;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::prelude::*;

use crate::http::dto::database_metrics::{DatabaseQueriesQuery, DatabaseQueriesResponse, QueryView};
use crate::http::dto::errors::ApiError;
use crate::models::{Server, Service, ServicePolicy, User};
use crate::services::agent::AgentRegistry;
use crate::services::agent::database_metrics::{self, Asked, QueryStatus};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    registry: Inject<AgentRegistry>,
    service: Service,
    Query(query): Query<DatabaseQueriesQuery>,
) -> laravel::Result<Json<DatabaseQueriesResponse>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    if owner_id(&query.container) != Some(service.id) {
        return Err(ApiError::response(
            StatusCode::NOT_FOUND,
            "container_not_found",
            "This service has no such container.",
        ));
    }
    let server = match service.server_id {
        Some(id) => Server::find(id).await?,
        None => None,
    };
    let view = query.view.unwrap_or(QueryView::Active);
    let asked = match &server {
        Some(server) => database_metrics::insights(&registry, server, &query.container, view).await,
        None => Asked::Unsupported,
    };
    let empty = |available, supported| DatabaseQueriesResponse {
        available,
        supported,
        status: QueryStatus::Gone,
        notice: String::new(),
        entries: Vec::new(),
    };
    Ok(Json(match asked {
        Asked::Answered(found) => DatabaseQueriesResponse {
            available: true,
            supported: true,
            status: found.status,
            notice: found.notice,
            entries: found.entries,
        },
        Asked::Unsupported => empty(true, false),
        Asked::Unreachable => empty(false, true),
        Asked::Gone => empty(true, true),
    }))
}
