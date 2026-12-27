use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use super::administered;
use super::containers::{Change, change};
use crate::http::dto::docker::{DockerChanged, OperateContainer, docker_error};
use crate::models::User;
use crate::services::server::docker::DockerObjectId;

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Path((server_id, container)): Path<(u64, String)>,
    Valid(form): Valid<OperateContainer>,
) -> laravel::Result<Json<DockerChanged>> {
    let server = administered(&user, server_id).await?;
    let id = DockerObjectId::parse(&container).map_err(docker_error)?;
    change(user, server, id, Change::Operate(form.operation)).await
}
