use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{ApiToken, TokenKind, TokenScope};

#[laravel::input]
#[validate(authenticated)]
pub struct StoreApiToken {
    #[validate(required, max_length(80))]
    pub name: String,
    /// A REST API token when absent.
    pub kind: Option<TokenKind>,
    /// Required for an MCP token. An API token without scopes has full access.
    #[validate(min_items(1), max_items(10))]
    pub scopes: Option<Vec<TokenScope>>,
    pub expires_at: Option<Timestamp>,
}

/// The only response that ever carries the plaintext token.
#[derive(Serialize)]
pub struct IssuedApiToken {
    pub token: String,
    pub record: ApiToken,
}

/// What `GET /api/v1/me` answers.
#[derive(Serialize)]
pub struct CurrentToken {
    pub token: ApiToken,
    pub user: TokenUser,
    pub workspace: TokenWorkspace,
    pub scopes: Vec<TokenScope>,
    pub expires_at: Option<Timestamp>,
}

#[derive(Serialize)]
pub struct TokenUser {
    pub id: u64,
    pub name: String,
    pub email: String,
}

#[derive(Serialize)]
pub struct TokenWorkspace {
    pub id: u64,
    pub name: String,
    /// Loaded with the same bearer token; `null` without an uploaded photo.
    pub avatar_url: Option<String>,
}
