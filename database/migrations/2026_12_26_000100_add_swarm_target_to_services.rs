use laravel::db::Transaction;

/// Null means "follow the server's role", so existing services on a manager behave as before.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("services", |table| {
            table.string("swarm_target").nullable();
        })
        .await?;
    Ok(())
}
