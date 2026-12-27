use laravel::db::Transaction;

/// A user stars at most one workspace now; whoever starred several keeps the latest.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "UPDATE workspace_members SET starred = FALSE \
         WHERE starred = TRUE AND EXISTS ( \
             SELECT 1 FROM workspace_members AS later \
             WHERE later.user_id = workspace_members.user_id AND later.starred = TRUE \
               AND (later.updated_at > workspace_members.updated_at \
                    OR (later.updated_at = workspace_members.updated_at AND later.id > workspace_members.id)) \
         )",
    )
    .statement()
    .await?;

    Ok(())
}
