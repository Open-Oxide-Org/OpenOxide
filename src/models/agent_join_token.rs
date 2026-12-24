use laravel::model::{BelongsTo, model};
use laravel::time::Timestamp;

use crate::models::Server;

#[model]
pub struct AgentJoinToken {
    pub id: u64,
    pub server_id: u64,
    #[serde(skip)]
    pub token_hash: String,
    pub expires_at: Timestamp,
    pub used_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,

    #[belongs_to]
    pub server: BelongsTo<Server>,
}
