//! `/api/v1` authenticates by bearer token only, so `acting_as` cannot stand in for one.

use app::models::{ApiToken, User, Workspace};
use laravel::model::create;

/// The `authorization` header of a new full-access token for the workspace `user` is in.
pub async fn bearer(user: &User) -> laravel::Result<String> {
    let user = User::find_or_fail(user.id).await?;
    let workspace = Workspace::active(&user).await?;
    let token = format!("oxo_{}", laravel::str::random(40));
    create!(ApiToken {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        name: "test",
        prefix: &token[..12],
        token_hash: ApiToken::hash(&token),
    })
    .await?;

    Ok(format!("Bearer {token}"))
}
