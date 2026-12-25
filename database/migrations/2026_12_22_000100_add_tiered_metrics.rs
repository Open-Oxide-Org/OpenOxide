use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("server_metrics", |table| {
            table.string("resolution").default("1m");
            table.double("cpu_max").default(0);
            table.big_integer("mem_used_max").default(0);
            table.double("net_rx_rate").default(0);
            table.double("net_tx_rate").default(0);
        })
        .await?;
    tx.schema()
        .alter("server_metrics", |table| {
            table.index(["server_id", "resolution", "recorded_at"]);
            table.index(["resolution", "recorded_at"]);
        })
        .await?;

    tx.schema()
        .create("container_metrics", |table| {
            table.id();
            table.foreign_id("server_id").constrained().cascade_on_delete();
            // No constraint: history outlives a deleted service until it is pruned.
            table.big_integer("service_id").nullable();
            table.string("name");
            table.string("resolution");
            table.double("cpu");
            table.double("cpu_max");
            table.big_integer("mem_used");
            table.big_integer("mem_max");
            table.big_integer("mem_limit");
            table.double("net_rx_rate");
            table.double("net_tx_rate");
            table.double("block_read_rate");
            table.double("block_write_rate");
            table.timestamp("recorded_at");

            table.index(["server_id", "name", "resolution", "recorded_at"]);
            table.index(["server_id", "resolution", "recorded_at"]);
            table.index(["resolution", "recorded_at"]);
        })
        .await
}
