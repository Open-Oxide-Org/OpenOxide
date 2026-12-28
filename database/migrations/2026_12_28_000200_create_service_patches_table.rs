use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("service_patches", |table| {
            table.id();
            table.foreign_id("service_id").constrained().cascade_on_delete();
            table.string("operation").default("update");
            table.string("path");
            // Encrypted; NULL for a delete.
            table.long_text("content").nullable();
            table.integer("size").default(0);
            table.boolean("enabled").default(true);
            // The Git blob the patch was first applied over, to notice upstream edits.
            table.string("base_blob").nullable();
            table.timestamps();
            table.unique(["service_id", "path"]);
        })
        .await?;

    tx.schema()
        .alter("services", |table| {
            table.text("patched_paths").nullable();
        })
        .await?;

    tx.schema()
        .alter("deployments", |table| {
            table.long_text("patches_snapshot").nullable();
            table.integer("patch_count").default(0);
        })
        .await
}
