use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::http::dto::workspaces::StarWorkspace;
use crate::models::{User, Workspace, WorkspaceMember};

/// Pins or unpins a workspace for the signed-in member only. Each member pins at most one, so
/// pinning another replaces it.
pub async fn update(
    Authenticated(user): Authenticated<User>,
    Params(id): Params<u64>,
    Valid(form): Valid<StarWorkspace>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::find(id).await?.ok_or_else(ApiError::not_found)?;
    let member = WorkspaceMember::query()
        .filter(WorkspaceMember::workspace_id.eq(workspace.id) & WorkspaceMember::user_id.eq(user.id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    member.star(form.starred).await?;

    Ok(Redirect::back())
}
