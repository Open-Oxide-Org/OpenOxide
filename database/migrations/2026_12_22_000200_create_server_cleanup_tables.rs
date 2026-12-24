use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_cleanup_settings", |table| {
            table
                .foreign_id("server_id")
                .primary()
                .constrained()
                .cascade_on_delete();
            table.boolean("enabled").default(false);
            table.text("schedule").default("0 3 * * *");
            table
                .text("targets_json")
                .default(r#"["images","containers","build_cache","networks"]"#);
            table.timestamp("last_run_at").nullable();
            table.text("last_status").nullable();
            table.big_integer("last_reclaimed_bytes").nullable();
            table.timestamp("updated_at");
        })
        .await?;

    tx.schema()
        .create("server_cleanup_runs", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.text("trigger");
            table.text("targets_json");
            table.text("status");
            table.big_integer("reclaimed_bytes").default(0);
            table.text("details_json").nullable();
            table.text("error").nullable();
            table.timestamp("started_at");
            table.timestamp("finished_at").nullable();
        })
        .await?;

    // The blueprint has no descending index; this statement reads the same on SQLite and Postgres.
    tx.query(
        "CREATE INDEX server_cleanup_runs_server_id_started_at_index \
         ON server_cleanup_runs (server_id, started_at DESC)",
    )
    .statement()
    .await?;
    Ok(())
}
