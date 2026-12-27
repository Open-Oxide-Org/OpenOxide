use laravel::auth::Authenticated;
use laravel::storage::{self, FileResponse};

use crate::http::dto::errors::ApiError;
use crate::models::{User, Workspace};

/// The photo of the token's own workspace; no id is taken, so no other can be asked for.
pub async fn show(Authenticated(user): Authenticated<User>) -> laravel::Result<FileResponse> {
    let workspace = Workspace::active(&user).await?;
    let path = workspace.workspace.photo_path.ok_or_else(ApiError::not_found)?;

    storage::response(&path)
}
