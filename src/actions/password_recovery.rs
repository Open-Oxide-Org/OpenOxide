//! Recovering an account from the server's command line, for panels that cannot send email.

use laravel::cache;
use laravel::db;
use laravel::model::{create, update};

use crate::actions::account_sessions;
use crate::models::{ApiToken, AuditLog, User};

/// Changes the password, signs the account out everywhere and records it, all or nothing.
pub async fn reset(mut user: User, password: &str, revoke_tokens: bool) -> laravel::Result<()> {
    db::transaction(async |_| {
        update!(user { password: password }).await?;
        account_sessions::sign_out(user.id).await?;
        if revoke_tokens {
            ApiToken::query().filter(ApiToken::user_id.eq(user.id)).delete().await?;
        }
        // Not `AuditRecorded`: its listener ignores failures, and an unrecorded reset must roll back.
        create!(AuditLog {
            user_id: Some(user.id),
            workspace_id: user.active_workspace_id,
            user_email: &user.email,
            action: "account.password_reset",
            category: "access",
            resource_type: "user",
            resource_name: Some(user.email.clone()),
            metadata: Some("Reset from the server command line".to_string()),
        })
        .await?;
        Ok(())
    })
    .await?;

    forget_reset_link(user.id).await
}

/// The framework keeps an emailed reset token under this cache key and offers no way to drop it.
async fn forget_reset_link(user_id: u64) -> laravel::Result<()> {
    cache::forget(&format!("password_reset:web:{user_id}")).await?;
    Ok(())
}
