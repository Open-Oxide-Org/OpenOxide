use laravel::db::Transaction;

/// A run parked at a long delay keeps where it stopped, so any worker can carry on after `wake_at`.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("workflow_runs", |table| {
            table.timestamp("wake_at").nullable();
            table.text("checkpoint").nullable();
            table.big_integer("parent_run_id").nullable();
            table.integer("depth").default(0);
        })
        .await?;
    tx.schema()
        .alter("workflow_runs", |table| {
            table.index(["status", "wake_at"]);
        })
        .await?;

    Ok(())
}
