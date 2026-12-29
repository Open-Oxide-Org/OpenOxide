use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::packages::SearchPackages;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server;
use crate::services::server::packages::InstalledList;
use crate::services::server::snapshot::{self, Kind, Snapshot};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(search): Query<SearchPackages>,
) -> laravel::Result<Json<Snapshot<InstalledList>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let refresh = search.refresh == Some(1);
    let installed = snapshot::read(server.id, Kind::Packages, refresh, move || {
        let server = server.clone();
        async move { server::packages::installed(&server).await }
    })
    .await?;

    let query = search.query.unwrap_or_default();
    Ok(Json(installed.map(|packages| match &search.names {
        Some(names) => server::packages::named(packages, names),
        None => server::packages::search(packages, &query),
    })))
}
