use axum::Extension;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::api_tokens::{CurrentToken, TokenUser, TokenWorkspace};
use crate::http::guards::ApiAccess;
use crate::models::{User, Workspace};

pub async fn show(
    Authenticated(user): Authenticated<User>,
    Extension(ApiAccess(token)): Extension<ApiAccess>,
) -> laravel::Result<Json<CurrentToken>> {
    let workspace = Workspace::active(&user).await?;

    Ok(Json(CurrentToken {
        scopes: token.granted_scopes(),
        expires_at: token.expires_at,
        user: TokenUser {
            id: user.id,
            name: user.name,
            email: user.email,
        },
        workspace: TokenWorkspace {
            id: workspace.id(),
            avatar_url: workspace.workspace.api_avatar_url(),
            name: workspace.workspace.name,
        },
        token,
    }))
}
