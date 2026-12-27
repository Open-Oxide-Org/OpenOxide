use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::lookup;
use crate::http::dto::api::server_metrics::{ServerMetricsQuery, ServerMetricsResource};
use crate::http::handlers::servers::with_latest_metrics;
use crate::models::User;
use crate::services::agent::{AgentRegistry, history};

/// Only read when a range has no rows to bound it, which never happens here.
const HISTORY_POINTS: u64 = 60;

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    registry: Inject<AgentRegistry>,
    Query(query): Query<ServerMetricsQuery>,
) -> laravel::Result<Json<ServerMetricsResource>> {
    let server = lookup::server(&user, id).await?;
    let range = query.range.unwrap_or_default();
    let history = history::server_history(&registry, &server, Some(range.stored()), HISTORY_POINTS).await?;
    let listing = with_latest_metrics(&registry, [server]).await?.remove(0);

    Ok(Json(ServerMetricsResource::new(listing, range, history)))
}
