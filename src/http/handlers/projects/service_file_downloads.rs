use laravel::auth::Authenticated;
use laravel::http::{Request, Response};
use laravel::prelude::*;

use super::service_files::target;
use crate::http::dto::files::ContainerFileQuery;
use crate::http::handlers::file_manager;
use crate::models::{Service, User};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Query(query): Query<ContainerFileQuery>,
    request: Request,
) -> laravel::Result<Response> {
    let target = target(&user, service, &query).await?;

    file_manager::download(target, query.file_path, query.inline, request).await
}
