use laravel::db;
use laravel::http::{Json, StatusCode};
use laravel::model::create;
use laravel::prelude::*;
use serde_json::json;

use crate::events::AuditRecorded;
use crate::http::dto::api_tokens::{IssuedApiToken, StoreApiToken};
use crate::http::dto::errors::ApiError;
use crate::models::{ApiToken, TokenKind, TokenScope, User, Workspace};

const PREFIX_CHARS: usize = 12;

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Json<Vec<ApiToken>>> {
    Ok(Json(
        ApiToken::query()
            .filter(ApiToken::user_id.eq(user.id))
            .order_by(ApiToken::id.desc())
            .get()
            .await?,
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreApiToken>,
) -> laravel::Result<(StatusCode, Json<IssuedApiToken>)> {
    let kind = form.kind.unwrap_or_default();
    let scopes = form.scopes.clone().map(|mut scopes| {
        scopes.push(TokenScope::Read);
        scopes.sort();
        scopes.dedup();
        scopes
    });
    if kind == TokenKind::Mcp {
        match &scopes {
            None => return Err(invalid("scopes", "Choose the scopes of an MCP token.")),
            Some(scopes) if scopes.contains(&TokenScope::Secrets) => {
                return Err(invalid("scopes", "MCP tokens cannot read secrets."));
            }
            Some(_) => {}
        }
    }
    let expires_at = form.expires_at;
    if expires_at.is_some_and(|at| at <= laravel::now().into()) {
        return Err(invalid("expires_at", "The expiry must be in the future."));
    }
    let detail = scopes.as_ref().map(|scopes| {
        let names: Vec<&str> = scopes.iter().map(|scope| scope.name()).collect();
        let surface = match kind {
            TokenKind::Api => "API",
            TokenKind::Mcp => "MCP",
        };
        format!("{surface} scopes: {}", names.join(", "))
    });
    let active = Workspace::active(&user).await?;
    let token = format!("oxo_{}", laravel::str::random(40));
    let record = create!(ApiToken {
        user_id: user.id,
        workspace_id: Some(active.id()),
        name: form.name.as_str(),
        prefix: &token[..PREFIX_CHARS],
        token_hash: ApiToken::hash(&token),
        kind: kind,
        scopes: scopes.map(db::Json),
        expires_at: expires_at,
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "api_token.created",
        "access",
        "api_token",
        Some(&record.name),
        detail.as_deref(),
    )
    .await;

    Ok((StatusCode::CREATED, Json(IssuedApiToken { token, record })))
}

fn invalid(field: &str, message: &str) -> laravel::Error {
    ApiError::fields(message, json!({ field: [message] }))
}

pub async fn destroy(Authenticated(user): Authenticated<User>, Params(id): Params<u64>) -> laravel::Result<StatusCode> {
    let token = ApiToken::query()
        .filter(ApiToken::id.eq(id) & ApiToken::user_id.eq(user.id))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)?;
    let name = token.name.clone();
    token.delete().await?;

    AuditRecorded::emit(&user, "api_token.revoked", "access", "api_token", Some(&name), None).await;

    Ok(StatusCode::NO_CONTENT)
}
