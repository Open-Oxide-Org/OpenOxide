use laravel::db::Transaction;

/// A push that arrives during a deploy waits here; later pushes overwrite it.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("services", |table| {
            table.timestamp("pending_deploy_at").nullable();
            table.string("pending_deploy_commit").nullable();
            table.string("pending_deploy_request_id").nullable();
        })
        .await?;
    Ok(())
}
