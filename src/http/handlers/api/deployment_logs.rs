use laravel::auth::Authenticated;
use laravel::http::{Json, Query};
use laravel::prelude::*;
use serde_json::{Value, json};

use super::lookup;
use crate::http::dto::deployments::DeploymentLogQuery;
use crate::models::User;
use crate::services::log_files;

/// The log text past byte `from`, so a follower fetches only what is new.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Query(q): Query<DeploymentLogQuery>,
) -> laravel::Result<Json<Value>> {
    let deployment = lookup::deployment(&user, id).await?;
    let (text, offset) = log_files::read_from(deployment.log_path.as_deref(), q.from.unwrap_or(0)).await;

    Ok(Json(json!({
        "text": text,
        "offset": offset,
        "done": deployment.status.is_finished(),
    })))
}
