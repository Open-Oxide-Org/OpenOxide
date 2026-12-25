use serde::Serialize;

use crate::models::{ApiToken, McpScope};

#[laravel::input]
#[validate(authenticated)]
pub struct StoreApiToken {
    #[validate(required, max_length(80))]
    pub name: String,
    /// Present for an MCP token; absent for a REST API token.
    #[validate(min_items(1), max_items(10))]
    pub scopes: Option<Vec<McpScope>>,
}

/// The only response that ever carries the plaintext token.
#[derive(Serialize)]
pub struct IssuedApiToken {
    pub token: String,
    pub record: ApiToken,
}
