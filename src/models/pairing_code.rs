use laravel::db::Json;
use laravel::model::model;
use laravel::time::Timestamp;

use crate::models::TokenScope;

/// A short-lived, single-use code a phone trades for its own API token.
#[model]
pub struct PairingCode {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: u64,
    pub api_token_id: Option<u64>,
    #[serde(skip)]
    pub code_hash: String,
    pub scopes: Json<Vec<TokenScope>>,
    pub token_expires_at: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub used_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
