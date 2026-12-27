use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("pairing_codes", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.foreign_id("workspace_id").constrained().cascade_on_delete();
            // Set when a token issued the code, so revoking it also kills the code.
            table
                .foreign_id("api_token_id")
                .nullable()
                .constrained()
                .cascade_on_delete();
            table.string("code_hash").unique();
            table.text("scopes");
            table.timestamp("token_expires_at").nullable();
            table.timestamp("expires_at");
            table.timestamp("used_at").nullable();
            table.timestamps();
        })
        .await
}
