use laravel::db::Transaction;

/// Which of a server's addresses its Swarm traffic uses.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("servers", |table| {
            table.string("swarm_address_source").default("public");
        })
        .await
}
