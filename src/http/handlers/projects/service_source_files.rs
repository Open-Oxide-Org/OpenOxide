use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::actions;
use crate::http::dto::services::SourceFiles;
use crate::models::{Service, ServicePolicy, User};

pub async fn index(Authenticated(user): Authenticated<User>, service: Service) -> laravel::Result<Json<SourceFiles>> {
    let service = Service::query().with(Service::project).find_or_fail(service.id).await?;
    user.authorize(ServicePolicy::update, &service).await?;

    Ok(Json(actions::source_files::list(&service).await?))
}
