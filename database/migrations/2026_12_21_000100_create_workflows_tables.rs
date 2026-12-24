use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("workflows", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table
                .foreign_id("workspace_id")
                .nullable()
                .references("workspaces")
                .null_on_delete();
            table.string("name");
            table.string("description").nullable();
            table.json("trigger");
            table.json("graph");
            table.boolean("enabled").default(true);
            table.string("webhook_hash").nullable();
            table.timestamp("next_run_at").nullable();
            table.timestamp("last_run_at").nullable();
            table.string("last_status").nullable();
            table.timestamps();

            table.unique(["webhook_hash"]);
            table.index(["workspace_id"]);
            table.index(["enabled", "next_run_at"]);
        })
        .await?;

    tx.schema()
        .create("workflow_runs", |table| {
            table.id();
            table.foreign_id("workflow_id").constrained().cascade_on_delete();
            table.string("status");
            table.string("trigger_kind");
            table.text("trigger_payload").nullable();
            table.string("log_path").nullable();
            table.timestamp("started_at").nullable();
            table.timestamp("finished_at").nullable();
            table.timestamps();

            table.index(["workflow_id"]);
        })
        .await?;

    tx.schema()
        .create("workflow_run_steps", |table| {
            table.id();
            table.foreign_id("workflow_run_id").constrained().cascade_on_delete();
            table.string("node_id");
            table.string("kind");
            table.string("status");
            table.integer("exit_code").nullable();
            table.timestamp("started_at").nullable();
            table.timestamp("finished_at").nullable();
            table.timestamps();

            table.unique(["workflow_run_id", "node_id"]);
        })
        .await
}
