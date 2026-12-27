use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("push_devices", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.foreign_id("workspace_id").constrained().cascade_on_delete();
            // Revoking the phone's token unregisters it.
            table.foreign_id("api_token_id").constrained().cascade_on_delete();
            table.string("installation_id");
            table.string("name");
            table.string("platform");
            table.string("provider");
            table.text("push_token");
            table.timestamp("last_seen_at");
            table.timestamps();

            table.unique(["user_id", "workspace_id", "installation_id"]);
        })
        .await
}
