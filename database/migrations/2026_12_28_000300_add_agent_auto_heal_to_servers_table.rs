use laravel::db::Transaction;

/// Auto-heal is on unless it was switched off for the server.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("servers", |table| {
            table.boolean("agent_auto_heal_disabled").default(false);
            table.timestamp("last_agent_heal_at").nullable();
        })
        .await
}
