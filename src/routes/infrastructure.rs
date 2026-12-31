use laravel::http::middleware::{LimitBody, LimitUploads, Throttle, Timeout};
use laravel::prelude::*;
use laravel::routing::resource;

use crate::http::handlers::servers::docker::{
    container_file_contents, container_file_directories, container_file_downloads, container_file_renames,
    container_file_uploads, container_files,
};
use crate::http::handlers::servers::{
    agent, agent_commands, agent_upgrades, cleanups, cluster_cleanups, container_metrics, firewall_rules, firewalls,
    package_removals, package_runs, package_search, packages, process_signals, processes, reboots, setup, swarm,
    swarm_drain_previews, swarm_join_tokens, swarm_joins, swarm_nodes, updates,
};
use crate::http::handlers::servers::{
    disk_usage, file_contents, file_directories, file_downloads, file_renames, file_uploads, files,
};
use crate::http::handlers::servers::{networks as server_networks, swarm_addresses};
use crate::http::handlers::servers::{systemd_actions, systemd_logs, systemd_timers, systemd_units};
use crate::http::handlers::{
    certificate_installations, certificate_regenerations, certificates, infra, proxy_modes, run_log_streams,
    schedule_cancellations, schedule_runs, schedules, servers, ssh_keys, swarm_overview, swarm_syncs, tags,
    workflow_exports, workflow_imports, workflow_runs, workflow_templates, workflow_webhook_rotations, workflows,
};
use crate::http::handlers::{network_peer_configs, network_peers, network_preflights, network_syncs, networks};
use crate::http::middleware::terminal_proxy;
use crate::routes::{connection_test_limit, reboot_limit, server_control_limit, setup_limit};

pub fn routes(route: &mut Router) {
    resource!(tags);

    resource!(certificates);
    route.get("/certificates/{certificate}/renewals", certificates::renewals);
    route.post("/certificates/{certificate}/renewals", certificates::store_renewal);
    route.post(
        "/certificates/{certificate}/installations",
        certificate_installations::store,
    );
    route.post(
        "/certificates/{certificate}/regenerations",
        certificate_regenerations::store,
    );

    resource!(ssh_keys);
    route.post("/ssh-keys/generate", ssh_keys::generate);

    resource!(servers);
    route
        .post("/servers/test", servers::test_raw)
        .middleware(connection_test_limit());
    route
        .post("/servers/{server}/test", servers::test_connection)
        .middleware(connection_test_limit());
    route
        .post("/servers/{server}/setup", setup::store)
        .middleware(setup_limit());
    route.get("/servers/{server}/setup/stream", setup::show);
    route.get("/servers/{server}/setup/log", setup::log);
    route.get("/servers/{server}/setups", setup::index);
    route.post("/servers/{server}/terminal", servers::terminal_open);
    route.get("/ws/terminal", terminal_proxy);

    network_routes(route);

    route.get("/swarm", swarm_overview::index);
    route.post("/swarm/syncs", swarm_syncs::store);
    route.get("/servers/{server}/swarm", swarm::show);
    route.post("/servers/{server}/swarm", swarm::store);
    route.delete("/servers/{server}/swarm", swarm::destroy);
    route.get("/servers/{server}/swarm/join-tokens", swarm_join_tokens::show);
    route.post("/servers/{server}/swarm/joins", swarm_joins::store);
    route.patch("/servers/{server}/swarm/nodes/{node}", swarm_nodes::update);
    route.delete("/servers/{server}/swarm/nodes/{node}", swarm_nodes::destroy);
    route.get(
        "/servers/{server}/swarm/nodes/{node}/drain-preview",
        swarm_drain_previews::show,
    );

    route.post("/servers/{server}/proxy/modes", proxy_modes::store);

    route.get("/servers/{server}/containers", servers::containers::index);
    route.get("/servers/{server}/container-metrics", container_metrics::index);
    file_routes(route);
    container_file_routes(route);
    crate::http::handlers::servers::fail2ban::routes(route);
    crate::http::handlers::servers::docker::routes(route);
    route.get("/servers/{server}/firewall", firewalls::show);
    // Enabling waits for the host to take a new connection, which can pass the default timeout.
    route
        .put("/servers/{server}/firewall", firewalls::update)
        .middleware(server_control_limit())
        .middleware(Timeout::after(2.minutes()));
    route
        .post("/servers/{server}/firewall/rules", firewall_rules::store)
        .middleware(server_control_limit())
        .middleware(Timeout::after(2.minutes()));
    route
        .delete(
            "/servers/{server}/firewall/rules/{fingerprint}",
            firewall_rules::destroy,
        )
        .middleware(server_control_limit())
        .middleware(Timeout::after(2.minutes()));
    // A cold dnf metadata cache makes the security query slower than the default timeout.
    route
        .get("/servers/{server}/updates", updates::show)
        .middleware(Timeout::after(2.minutes()));
    route.get("/servers/{server}/packages", packages::index);
    route.get("/servers/{server}/packages/search", package_search::index);
    route.get("/servers/{server}/packages/{name}/removal", package_removals::show);
    route.get("/servers/{server}/package-runs", package_runs::index);
    route
        .post("/servers/{server}/package-runs", package_runs::store)
        .middleware(server_control_limit());
    route.get("/servers/{server}/package-runs/{run}/stream", package_runs::show);
    route.get("/servers/{server}/package-runs/{run}/log", package_runs::log);
    route.get("/servers/{server}/processes", processes::index);
    route
        .post("/servers/{server}/processes/{pid}/signal", process_signals::store)
        .middleware(server_control_limit());
    route.get("/servers/{server}/systemd/units", systemd_units::index);
    route.get("/servers/{server}/systemd/units/{unit}", systemd_units::show);
    route.get("/servers/{server}/systemd/units/{unit}/logs", systemd_logs::show);
    // A stop waits for the unit, which can pass the default timeout.
    route
        .post("/servers/{server}/systemd/units/{unit}/actions", systemd_actions::store)
        .middleware(server_control_limit())
        .middleware(Timeout::after(2.minutes()));
    route.get("/servers/{server}/systemd/timers", systemd_timers::index);
    crate::http::handlers::servers::host_logs::routes(route);
    route.get("/servers/{server}/reboot", reboots::show);
    route
        .post("/servers/{server}/reboot", reboots::store)
        .middleware(reboot_limit());
    route
        .delete("/servers/{server}/reboot", reboots::destroy)
        .middleware(reboot_limit());
    // `docker system df` alone can pass the default 30 seconds on a full host, and pruning runs longer.
    route
        .get("/servers/{server}/cleanup", cleanups::show)
        .middleware(Timeout::after(2.minutes()));
    route.put("/servers/{server}/cleanup/settings", cleanups::update);
    route
        .post("/servers/{server}/cleanup/run", cleanups::run)
        .middleware(Timeout::after(35.minutes()));
    route
        .post("/servers/{server}/cleanup/cluster", cluster_cleanups::store)
        .middleware(Timeout::after(35.minutes()));
    route.get("/servers/{server}/agent", agent::show);
    route.post("/servers/{server}/agent/upgrades", agent_upgrades::store);
    route.delete("/servers/{server}/agent", agent::destroy);
    route.post("/servers/{server}/agent/join-token", servers::agent_join_tokens::store);
    route.delete(
        "/servers/{server}/agent/join-token",
        servers::agent_join_tokens::destroy,
    );
    resource!(servers::schedules::{store});
    resource!(servers::agent_commands::{index, store, show}).shallow();
    route.get("/agent-commands/{agent_command}/output", agent_commands::output::show);

    resource!(schedules);
    route.patch("/schedules/{schedule}/enabled", schedules::update_enabled);
    route.post("/schedules/{schedule}/run", schedules::run_now);
    route.get("/schedules/{schedule}/runs", schedule_runs::index);
    route.get("/schedules/{schedule}/runs/{run}/log", schedule_runs::show);
    route.get(
        "/schedules/{schedule}/runs/{run}/log/stream",
        run_log_streams::schedule_run,
    );
    route.post("/schedules/{schedule}/cancellations", schedule_cancellations::store);

    resource!(workflows);
    route.post("/workflows/import", workflow_imports::store);
    route.post("/workflow-templates", workflow_templates::store);
    route.get("/workflows/{workflow}/export", workflow_exports::show);
    route.post(
        "/workflows/{workflow}/rotate-webhook",
        workflow_webhook_rotations::store,
    );
    route.post("/workflows/{workflow}/run", workflow_runs::store);
    route.get("/workflow-runs/{workflow_run}/log", workflow_runs::show);
    route.get(
        "/workflow-runs/{workflow_run}/log/stream",
        run_log_streams::workflow_run,
    );
    route.post("/workflow-runs/{workflow_run}/cancel", workflow_runs::cancel);

    route.get("/infra", infra::index);
    route.get("/infra/servers/{server}/status", infra::status);
    route.get("/infra/servers/{server}/files", infra::files);
    route.post("/infra/servers/{server}/files", infra::new_files::store);
    route.get("/infra/servers/{server}/files/content", infra::file_content);
    route.put("/infra/servers/{server}/files/content", infra::update_file_content);
    route.delete("/infra/servers/{server}/files/content", infra::delete_file_content);
    route.post("/infra/servers/{server}/files/directories", infra::directories::store);
    route.post("/infra/servers/{server}/apply", infra::apply);
    route.patch("/infra/servers/{server}/config", infra::update_config);
    route.post("/infra/servers/{server}/start", infra::start);
    route.post("/infra/servers/{server}/stop", infra::stop);
    route.post("/infra/servers/{server}/restart", infra::restart);
    route.get("/infra/servers/{server}/logs", infra::logs);
}

/// The private mesh. Preflight asks a host several things, so it gets longer than a page.
fn network_routes(route: &mut Router) {
    let inspecting = || Timeout::after(2.minutes());

    route.get("/networks", networks::index);
    route
        .post("/networks", networks::store)
        .middleware(server_control_limit());
    route
        .patch("/networks/{network}", networks::update)
        .middleware(server_control_limit());
    route
        .delete("/networks/{network}", networks::destroy)
        .middleware(server_control_limit());
    route
        .post("/networks/{network}/preflights", network_preflights::store)
        .middleware(server_control_limit())
        .middleware(inspecting());
    route
        .post("/networks/{network}/peers", network_peers::store)
        .middleware(server_control_limit())
        .middleware(inspecting());
    route
        .patch("/networks/{network}/peers/{peer}", network_peers::update)
        .middleware(server_control_limit());
    route
        .delete("/networks/{network}/peers/{peer}", network_peers::destroy)
        .middleware(server_control_limit());
    route.get("/networks/{network}/peers/{peer}/config", network_peer_configs::show);
    route
        .post("/networks/{network}/syncs", network_syncs::store)
        .middleware(server_control_limit());
    route.get("/servers/{server}/network", server_networks::show);
    // Moving a cluster to another address recreates it, which outlasts the default timeout.
    route
        .post("/servers/{server}/swarm/address", swarm_addresses::store)
        .middleware(server_control_limit())
        .middleware(Timeout::after(2.minutes()));
}

fn file_routes(route: &mut Router) {
    // One person saving and uploading outpaces the host-control limit.
    let changes = || Throttle::per_minute(120).bucket("server-files");
    // A large transfer over a slow link outlasts the default timeout.
    let transfer = || Timeout::after(5.minutes());

    route.get("/servers/{server}/disk-mounts", disk_usage::index);
    // A scan walks for up to 45 seconds, past the default timeout.
    route
        .get("/servers/{server}/disk-usage", disk_usage::show)
        .middleware(changes())
        .middleware(Timeout::after(2.minutes()));
    route.delete("/servers/{server}/disk-usage", disk_usage::destroy);
    route.get("/servers/{server}/files", files::index);
    route
        .post("/servers/{server}/files", files::store)
        .middleware(changes());
    route
        .delete("/servers/{server}/files", files::destroy)
        .middleware(changes())
        .middleware(transfer());
    route.get("/servers/{server}/files/content", file_contents::show);
    // 512 KiB of text can triple in size once JSON-escaped.
    route
        .put("/servers/{server}/files/content", file_contents::update)
        .middleware(changes())
        .middleware(LimitBody::megabytes(4));
    route
        .post("/servers/{server}/files/directories", file_directories::store)
        .middleware(changes());
    route
        .post("/servers/{server}/files/renames", file_renames::store)
        .middleware(changes());
    route
        .get("/servers/{server}/files/download", file_downloads::show)
        .middleware(transfer());
    route
        .post("/servers/{server}/files/uploads", file_uploads::store)
        .middleware(changes())
        .middleware(LimitUploads::megabytes(27))
        .middleware(transfer());
}

/// Any container on a server, with the limits of the server file manager.
fn container_file_routes(route: &mut Router) {
    let changes = || Throttle::per_minute(120).bucket("server-container-files");
    let transfer = || Timeout::after(5.minutes());

    route.get(
        "/servers/{server}/docker/containers/{container}/files",
        container_files::index,
    );
    route
        .post(
            "/servers/{server}/docker/containers/{container}/files",
            container_files::store,
        )
        .middleware(changes());
    route
        .delete(
            "/servers/{server}/docker/containers/{container}/files",
            container_files::destroy,
        )
        .middleware(changes())
        .middleware(transfer());
    route.get(
        "/servers/{server}/docker/containers/{container}/files/content",
        container_file_contents::show,
    );
    route
        .put(
            "/servers/{server}/docker/containers/{container}/files/content",
            container_file_contents::update,
        )
        .middleware(changes())
        .middleware(LimitBody::megabytes(4));
    route
        .post(
            "/servers/{server}/docker/containers/{container}/files/directories",
            container_file_directories::store,
        )
        .middleware(changes());
    route
        .post(
            "/servers/{server}/docker/containers/{container}/files/renames",
            container_file_renames::store,
        )
        .middleware(changes());
    route
        .get(
            "/servers/{server}/docker/containers/{container}/files/download",
            container_file_downloads::show,
        )
        .middleware(transfer());
    route
        .post(
            "/servers/{server}/docker/containers/{container}/files/uploads",
            container_file_uploads::store,
        )
        .middleware(changes())
        .middleware(LimitUploads::megabytes(27))
        .middleware(transfer());
}
