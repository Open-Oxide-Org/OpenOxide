use laravel::db::Transaction;

/// Such a run's output stays in the host's own log; earlier runs were copied to the panel.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("server_package_runs", |table| {
            table.boolean("log_on_host").default(false);
        })
        .await
}
