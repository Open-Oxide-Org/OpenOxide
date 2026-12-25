use laravel::config::session::Driver;
use laravel::db::{self, Builder, col, values};

use crate::events::{DashboardInvalidated, DashboardScope};

pub fn owned_sessions(user_id: u64) -> laravel::Result<Builder> {
    let config = &laravel::config().session;
    if config.driver != Driver::Database {
        return Err(laravel::abort(404));
    }

    let sessions = db::table(config.table.as_str());
    let sessions = match &config.connection {
        Some(name) => sessions.connection(name),
        None => sessions,
    };
    Ok(sessions.filter(col("user_id").eq(user_id)))
}

/// Signs a user out everywhere. Only database sessions can be found by user; with another
/// driver this only stops remember-me cookies from starting new ones.
pub async fn sign_out(user_id: u64) -> laravel::Result<()> {
    if laravel::config().session.driver != Driver::Database {
        tracing::warn!(
            user_id,
            "Sessions cannot be revoked without the database session driver"
        );
        return forget_remember_token(user_id).await;
    }
    revoke(user_id, owned_sessions(user_id)?).await
}

async fn forget_remember_token(user_id: u64) -> laravel::Result<()> {
    db::table("users")
        .filter(col("id").eq(user_id))
        .update(values! { remember_token: None::<String> })
        .await?;
    Ok(())
}

pub async fn revoke(user_id: u64, sessions: Builder) -> laravel::Result<()> {
    let removed = db::transaction(async |_| {
        // Remember-me cookies share one token and could otherwise restore a revoked session.
        forget_remember_token(user_id).await?;
        sessions.delete().await
    })
    .await?;
    if removed > 0 {
        DashboardInvalidated::new(user_id, DashboardScope::Settings, None)
            .after_commit()
            .await;
    }
    Ok(())
}
