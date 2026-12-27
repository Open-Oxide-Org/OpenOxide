use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("in_app_notifications", |table| {
            table.foreign_id("workspace_id").nullable();
            table.index(["workspace_id", "user_id"]);
        })
        .await
}
