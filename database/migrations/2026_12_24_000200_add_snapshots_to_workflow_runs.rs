use laravel::db::Transaction;

/// A run keeps the graph it started with, so editing the workflow cannot shift what a waiting run
/// does next, and a step remembers the deployment it started, so that deployment cannot start the
/// same workflow again.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("workflow_runs", |table| {
            table.text("graph").nullable();
        })
        .await?;
    tx.schema()
        .alter("workflow_run_steps", |table| {
            table.big_integer("deployment_id").nullable();
            table.index(["deployment_id"]);
        })
        .await?;

    Ok(())
}
