use laravel::db::Transaction;

/// One-time tokens that enroll a host without SSH. Only the SHA-256 of a token is stored.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("agent_join_tokens", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.string("token_hash").unique();
            table.timestamp("expires_at");
            table.timestamp("used_at").nullable();
            table.timestamp("revoked_at").nullable();
            table.timestamps();
        })
        .await?;

    Ok(())
}
