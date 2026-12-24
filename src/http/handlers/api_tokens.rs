use laravel::db;
use laravel::http::{Json, StatusCode};
use laravel::model::create;
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::api_tokens::{IssuedApiToken, StoreApiToken};
use crate::http::dto::errors::ApiError;
use crate::models::{ApiToken, McpScope, User, Workspace};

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
    let active = Workspace::active(&user).await?;
    let token = format!("oxo_{}", laravel::str::random(40));
    let scopes = form.scopes.clone().map(|mut scopes| {
        scopes.push(McpScope::Read);
        scopes.sort();
        scopes.dedup();
        scopes
    });
    let detail = scopes.as_ref().map(|scopes| {
        let names: Vec<&str> = scopes.iter().map(|scope| scope.name()).collect();
        format!("MCP scopes: {}", names.join(", "))
    });
    let record = create!(ApiToken {
        user_id: user.id,
        workspace_id: Some(active.id()),
        name: form.name.as_str(),
        prefix: &token[..PREFIX_CHARS],
        token_hash: ApiToken::hash(&token),
        scopes: scopes.map(db::Json),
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
