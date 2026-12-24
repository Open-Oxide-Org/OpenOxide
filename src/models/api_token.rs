use laravel::db::Json;
use laravel::model::{BelongsTo, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::User;

/// What an MCP token may do. A token without scopes is a REST API token.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum McpScope {
    Read,
    Logs,
    Deploy,
    Write,
    Dangerous,
}

impl McpScope {
    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Logs => "logs",
            Self::Deploy => "deploy",
            Self::Write => "write",
            Self::Dangerous => "dangerous",
        }
    }
}

#[model]
pub struct ApiToken {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub name: String,
    /// The start of the token, so its owner can tell tokens apart.
    pub prefix: String,
    #[serde(skip)]
    pub token_hash: String,
    pub scopes: Option<Json<Vec<McpScope>>>,
    pub last_used_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub user: BelongsTo<User>,
}

impl ApiToken {
    pub fn hash(token: &str) -> String {
        format!("{:x}", Sha256::digest(token.as_bytes()))
    }
}
