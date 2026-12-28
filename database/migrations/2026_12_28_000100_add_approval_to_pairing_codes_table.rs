use laravel::db::Transaction;

/// A scanned code now waits for its owner to allow the phone before any token is handed over.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("pairing_codes", |table| {
            table.string("status").default("waiting");
            table.string("claim_id").nullable();
            table.string("poll_secret_hash").nullable();
            table.string("device_name").nullable();
            table.string("platform").nullable();
            table.string("os_version").nullable();
            table.string("app_version").nullable();
            table.string("ip").nullable();
            // The approved token, not yet handed to the phone or already with it.
            table.big_integer("issued_token_id").nullable();
            table.index("claim_id");
        })
        .await
}
