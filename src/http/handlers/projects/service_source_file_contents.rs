use laravel::auth::Authenticated;
use laravel::http::{Json, Query};
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::services::{SourceFileQuery, SourceFileView};
use crate::models::{Service, ServicePolicy, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<SourceFileQuery>,
) -> laravel::Result<Json<SourceFileView>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    Ok(Json(actions::source_files::read(&service, &query.file_path).await?))
}
