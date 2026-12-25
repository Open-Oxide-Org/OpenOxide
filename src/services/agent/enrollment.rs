//! Enrolls a host without SSH: a short-lived, single-use join token is exchanged for the server's
//! agent token and certificate.

use laravel::model::{create, update};
use laravel::time::{Dates, Timestamp, ToSpan};

use super::releases;
use crate::models::{AgentJoinToken, Server};

pub const TOKEN_MINUTES: i64 = 15;
const PREFIX: &str = "oxj_";

/// The plain token, shown once.
pub struct Issued {
    pub token: String,
    pub expires_at: Timestamp,
}

fn hash(token: &str) -> String {
    releases::hex_digest(token.as_bytes())
}

/// A new token for `server`, replacing any still outstanding.
pub async fn issue(server: &Server) -> laravel::Result<Issued> {
    revoke(server).await?;
    let token = format!("{PREFIX}{}", laravel::str::random(48));
    let expires_at: Timestamp = laravel::now().plus(TOKEN_MINUTES.minutes()).into();
    let token_hash = hash(&token);
    create!(AgentJoinToken {
        server_id: server.id,
        token_hash: token_hash.as_str(),
        expires_at: expires_at,
    })
    .await?;

    Ok(Issued { token, expires_at })
}

pub async fn revoke(server: &Server) -> laravel::Result<()> {
    update!(AgentJoinToken::query().filter(
        AgentJoinToken::server_id.eq(server.id)
            & AgentJoinToken::used_at.is_null()
            & AgentJoinToken::revoked_at.is_null()
    ) {
        revoked_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;
    Ok(())
}

/// The unused, unexpired, unrevoked token matching `presented`.
pub async fn find(presented: &str) -> laravel::Result<Option<AgentJoinToken>> {
    let token_hash = hash(presented);
    AgentJoinToken::query()
        .filter(AgentJoinToken::token_hash.eq(token_hash.as_str()))
        .filter(AgentJoinToken::used_at.is_null())
        .filter(AgentJoinToken::revoked_at.is_null())
        .filter(AgentJoinToken::expires_at.gt(laravel::now()))
        .first()
        .await
}

/// Spends the token; `false` if another request, a revocation or its expiry got there first.
pub async fn consume(token: &AgentJoinToken) -> laravel::Result<bool> {
    let spent = update!(AgentJoinToken::query().filter(
        AgentJoinToken::id.eq(token.id)
            & AgentJoinToken::used_at.is_null()
            & AgentJoinToken::revoked_at.is_null()
            & AgentJoinToken::expires_at.gt(laravel::now())
    ) {
        used_at: Some(laravel::now()),
        updated_at: laravel::now(),
    })
    .await?;
    Ok(spent == 1)
}
