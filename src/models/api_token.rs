use laravel::db::Json;
use laravel::model::{BelongsTo, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::User;

/// What a scoped token may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum TokenScope {
    Read,
    Logs,
    Deploy,
    Write,
    Dangerous,
    Secrets,
}

impl TokenScope {
    pub const ALL: [Self; 6] = [
        Self::Read,
        Self::Logs,
        Self::Deploy,
        Self::Write,
        Self::Dangerous,
        Self::Secrets,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Logs => "logs",
            Self::Deploy => "deploy",
            Self::Write => "write",
            Self::Dangerous => "dangerous",
            Self::Secrets => "secrets",
        }
    }
}

/// Which surface a token opens: `/api/v1` or `/mcp`, never both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum TokenKind {
    #[default]
    Api,
    Mcp,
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
    #[default]
    pub kind: TokenKind,
    /// Absent on an API token with full access.
    pub scopes: Option<Json<Vec<TokenScope>>>,
    pub expires_at: Option<Timestamp>,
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

    pub fn is_expired(&self) -> bool {
        self.expires_at.is_some_and(|at| at <= laravel::now().into())
    }

    /// The scopes this token holds; an unscoped API token holds every one.
    pub fn granted_scopes(&self) -> Vec<TokenScope> {
        self.scopes
            .as_ref()
            .map_or_else(|| TokenScope::ALL.to_vec(), |scopes| scopes.0.clone())
    }
}
