use laravel::db::Transaction;

/// Scopes used to be what made a token an MCP one; the kind says it now.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("api_tokens", |table| {
            table.string("kind").default("api");
            table.timestamp("expires_at").nullable();
        })
        .await?;
    tx.query("UPDATE api_tokens SET kind = 'mcp' WHERE scopes IS NOT NULL")
        .statement()
        .await?;

    Ok(())
}
