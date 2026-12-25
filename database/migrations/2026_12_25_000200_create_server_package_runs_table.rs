use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("server_package_runs", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table.string("operation");
            table.text("packages");
            table.string("status").default("queued");
            table.string("unit");
            table.big_integer("host_offset").default(0);
            table.integer("exit_code").nullable();
            table.text("message").nullable();
            table.string("log_path").nullable();
            table.timestamp("finished_at").nullable();
            table.timestamps();

            table.index(["server_id", "status"]);
        })
        .await
}
