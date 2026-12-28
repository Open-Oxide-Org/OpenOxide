use laravel::db::Transaction;

/// The private mesh: one network per workspace, its servers and devices as peers.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("wireguard_networks", |table| {
            table.id();
            table.foreign_id("user_id").constrained().cascade_on_delete();
            table
                .foreign_id("workspace_id")
                .nullable()
                .constrained()
                .cascade_on_delete();
            table.string("name");
            table.string("cidr");
            table.integer("listen_port").default(51820);
            table.integer("mtu").default(1420);
            // Bumped on every membership change; servers converge to it.
            table.integer("revision").default(1);
            table.timestamps();
            table.unique(["workspace_id"]);
        })
        .await?;

    tx.schema()
        .create("wireguard_peers", |table| {
            table.id();
            table
                .foreign_id("wireguard_network_id")
                .constrained()
                .cascade_on_delete();
            // NULL for a device. Unique: a server belongs to one mesh.
            table
                .foreign_id("server_id")
                .nullable()
                .constrained()
                .cascade_on_delete();
            table.string("kind");
            table.string("name").nullable();
            table.string("public_key").unique();
            // Encrypted; NULL when the user supplied only a public key.
            table.long_text("private_key_encrypted").nullable();
            table.string("address");
            table.string("endpoint_host").nullable();
            table.integer("listen_port").nullable();
            table.boolean("enabled").default(true);
            table.string("status").default("pending");
            table.integer("applied_revision").default(0);
            // Devices: the revision their downloaded config was built from; 0 once it is outdated.
            table.integer("exported_revision").nullable();
            table.boolean("firewall_rule_added").default(false);
            table.text("last_error").nullable();
            table.timestamp("last_handshake_at").nullable();
            table.big_integer("rx_bytes").default(0);
            table.big_integer("tx_bytes").default(0);
            table.timestamp("stats_at").nullable();
            table.timestamps();
            table.unique(["server_id"]);
            table.unique(["wireguard_network_id", "address"]);
        })
        .await
}
