use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::snapshot::Reread;
use crate::models::{Server, ServerPolicy, User};
use crate::services::server;
use crate::services::server::inspection::UpdatesReport;
use crate::services::server::snapshot::{self, Kind, Snapshot};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    server: Server,
    Query(reread): Query<Reread>,
) -> laravel::Result<Json<Snapshot<UpdatesReport>>> {
    user.authorize(ServerPolicy::view, &server).await?;

    let inspected = snapshot::read(server.id, Kind::Updates, reread.forced(), move || {
        let server = server.clone();
        async move { server::inspection::updates(&server).await }
    })
    .await?;

    Ok(Json(inspected))
}
