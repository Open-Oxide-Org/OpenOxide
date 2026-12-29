use laravel::db::Transaction;

/// The Ed25519 `EndpointId` of the server's paired host.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("servers", |table| {
            table.string("agent_endpoint_id").nullable();
            table.unique(["agent_endpoint_id"]);
        })
        .await
}
