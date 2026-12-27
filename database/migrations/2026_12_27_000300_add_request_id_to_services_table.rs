use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("services", |table| {
            table.string("request_id").nullable();
            table.unique(["project_id", "request_id"]);
        })
        .await
}
