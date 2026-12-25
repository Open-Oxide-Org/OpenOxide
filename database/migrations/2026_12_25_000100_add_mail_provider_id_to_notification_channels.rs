use laravel::db::Transaction;

/// Email channels send through a saved mail provider instead of holding their own credentials.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("notification_channels", |table| {
            table
                .foreign_id("mail_provider_id")
                .nullable()
                .references("mail_providers")
                .null_on_delete();
            table.index(["mail_provider_id"]);
        })
        .await
}
