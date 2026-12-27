use axum::Extension;
use laravel::auth::RequestGuard;
use laravel::container::singleton;
use laravel::http::{Next, Request, Response, StatusCode, middleware};
use laravel::model::update;
use laravel::prelude::*;

use crate::http::dto::errors::ApiError;
use crate::models::{ApiToken, TokenKind, TokenScope, User, Workspace};

/// Guards `/api/v1` with the bearer tokens users issue under account settings.
#[singleton]
pub struct ApiGuard;

impl RequestGuard for ApiGuard {
    type User = User;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<User>> {
        let Some(token) = find_token(request).await? else {
            return Ok(None);
        };
        if token.kind != TokenKind::Api {
            return Ok(None);
        }
        let Some(user) = User::find(token.user_id).await? else {
            return Ok(None);
        };
        let Some(user) = pin_workspace(user, token.workspace_id).await? else {
            return Ok(None);
        };

        request.extensions_mut().insert(ApiAccess(token));

        Ok(Some(user))
    }
}

/// The API token behind this request.
#[derive(Clone)]
pub struct ApiAccess(pub ApiToken);

impl ApiAccess {
    pub fn allows(&self, scope: TokenScope) -> bool {
        self.0.granted_scopes().contains(&scope)
    }
}

/// Refuses an API token that was not given `scope`. Goes on every `/api/v1` route behind [`ApiGuard`].
#[middleware]
pub async fn require_scope(
    Extension(access): Extension<ApiAccess>,
    request: Request,
    next: Next,
    scope: TokenScope,
) -> laravel::Result<Response> {
    if !access.allows(scope) {
        return Err(ApiError::response(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            format!("This token needs the `{}` scope.", scope.name()),
        ));
    }

    Ok(next.run(request).await)
}

/// Like [`require_scope`], for a route that either of two scopes opens.
#[middleware]
pub async fn require_either_scope(
    Extension(access): Extension<ApiAccess>,
    request: Request,
    next: Next,
    first: TokenScope,
    second: TokenScope,
) -> laravel::Result<Response> {
    if !access.allows(first) && !access.allows(second) {
        return Err(ApiError::response(
            StatusCode::FORBIDDEN,
            "insufficient_scope",
            format!("This token needs the `{}` or `{}` scope.", first.name(), second.name()),
        ));
    }

    Ok(next.run(request).await)
}

/// What the MCP token behind this request may do, and where.
#[derive(Clone, Debug)]
pub struct McpAccess {
    pub token_id: u64,
    pub token_name: String,
    pub workspace_id: u64,
    pub scopes: Vec<TokenScope>,
}

/// Guards `/mcp`: only MCP tokens that belong to a workspace.
#[singleton]
pub struct McpGuard;

impl RequestGuard for McpGuard {
    type User = User;

    async fn user(&self, request: &mut Request) -> laravel::Result<Option<User>> {
        let challenge = || laravel::abort(401).with_header("WWW-Authenticate", "Bearer");
        let token = find_token(request).await?.ok_or_else(challenge)?;
        let (TokenKind::Mcp, Some(scopes), Some(workspace_id)) = (token.kind, token.scopes, token.workspace_id) else {
            return Err(challenge());
        };
        let user = User::find(token.user_id).await?.ok_or_else(challenge)?;
        let user = pin_workspace(user, Some(workspace_id)).await?.ok_or_else(challenge)?;

        request.extensions_mut().insert(McpAccess {
            token_id: token.id,
            token_name: token.name,
            workspace_id,
            scopes: scopes.0,
        });

        Ok(Some(user))
    }
}

async fn find_token(request: &Request) -> laravel::Result<Option<ApiToken>> {
    let Some(token) = request.bearer_token() else {
        return Ok(None);
    };
    let Some(mut token) = ApiToken::query()
        .filter(ApiToken::token_hash.eq(ApiToken::hash(token)))
        .first()
        .await?
    else {
        return Ok(None);
    };
    if token.is_expired() {
        return Ok(None);
    }
    // Written at most once a minute, so a busy client does not write on every request.
    if token
        .last_used_at
        .is_none_or(|at| at < (laravel::now() - 1.minutes()).into())
    {
        update!(token {
            last_used_at: Some(laravel::now()),
        })
        .await?;
    }

    Ok(Some(token))
}

/// The user as the token sees them: working in its workspace, wherever they are in the browser.
/// Only this request's copy changes. A token of a workspace the user has left no longer works.
async fn pin_workspace(mut user: User, workspace_id: Option<u64>) -> laravel::Result<Option<User>> {
    let workspace = match workspace_id {
        Some(id) => Workspace::find(id).await?,
        // Issued before workspaces existed.
        None => match Workspace::personal_of(user.id).await? {
            Some(personal) => Some(personal),
            None => return Ok(Some(user)),
        },
    };
    let Some(workspace) = workspace else {
        return Ok(None);
    };
    if workspace.role_of(user.id).await?.is_none() {
        return Ok(None);
    }
    user.active_workspace_id = Some(workspace.id);

    Ok(Some(user))
}
