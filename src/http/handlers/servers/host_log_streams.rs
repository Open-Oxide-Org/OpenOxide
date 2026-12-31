//! Follows a server's journal and tells the page when there is more.

use std::time::Duration;

use laravel::auth::Authenticated;
use laravel::http::sse::EventStream;
use laravel::prelude::*;

use super::host_logs::refusal;
use crate::http::dto::host_logs::HostLogQuery;
use crate::http::handlers::follow_stream::follow_stream;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host_logs::{self, HostLogError};

/// The reads it causes can write to the journal themselves (`sudo` over SSH), so this bounds how
/// often a follow can feed itself.
const GAP: Duration = Duration::from_secs(4);

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(query): Query<HostLogQuery>,
) -> laravel::Result<EventStream> {
    user.authorize(ServerPolicy::administer, &server).await?;
    host_logs::check(&query).map_err(refusal)?;
    let executor = ServerExecutor::new(&server).map_err(|error| refusal(HostLogError::Unavailable(error)))?;

    Ok(follow_stream(executor, GAP, async move |host, output| {
        host_logs::follow(&host, &query, output).await;
    }))
}
