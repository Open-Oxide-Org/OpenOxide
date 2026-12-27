//! Servers, backups, Docker and Swarm.

mod support;

use serde_json::{Value, json};
use support::{Cli, TOKEN, code, page, parsed, stderr, stdout};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

fn server(id: u64, name: &str) -> Value {
    json!({
        "id": id,
        "config": { "name": name, "host": "10.0.0.1", "port": 22, "username": "root", "ssh_key_id": 1 },
        "runtime": { "status": "online", "is_local": false, "agent_status": "connected", "docker_version": "28.0" },
    })
}

fn setup(status: &str) -> Value {
    json!({ "id": 4, "server_id": 1, "status": status, "message": null })
}

fn backup_run(id: u64, status: &str) -> Value {
    json!({ "id": id, "backup_id": 2, "operation": "backup", "status": status, "size_bytes": 10 })
}

fn ready(items: Value) -> Value {
    json!({ "state": "ready", "report": { "items": items } })
}

/// Answers `route` once with `body`, ahead of any other answer.
async fn first(cli: &Cli, route: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&cli.server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn servers_are_listed_and_found_by_id_or_name() {
    let cli = Cli::new().await;
    let servers = json!([server(1, "web"), server(2, "db"), server(3, "db")]);
    cli.answer("GET", "/api/v1/servers", 200, page(servers)).await;
    cli.answer("GET", "/api/v1/servers/1", 200, server(1, "web")).await;

    let table = cli.run(&["servers", "list"]);
    assert_eq!(code(&table), 0, "{}", stderr(&table));
    assert!(stdout(&table).contains("web") && stdout(&table).contains("10.0.0.1"));
    assert_eq!(parsed(&cli.run(&["servers", "list", "--json"]))[1]["id"], 2);

    assert_eq!(parsed(&cli.run(&["servers", "get", "web", "--json"]))["id"], 1);
    assert_eq!(code(&cli.run(&["servers", "get", "db"])), 5);
    assert_eq!(code(&cli.run(&["servers", "get", "nope"])), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_waits_for_how_it_ends() {
    const ROUTE: &str = "/api/v1/servers/1/setup";
    for (end, exit) in [("succeeded", 0), ("failed", 6)] {
        let cli = Cli::new().await;
        cli.answer("POST", ROUTE, 202, setup("queued")).await;
        first(&cli, ROUTE, setup("running")).await;
        cli.answer("GET", ROUTE, 200, setup(end)).await;

        let output = cli.run(&["servers", "setup", "1", "--wait", "--json"]);
        assert_eq!(code(&output), exit, "{}", stderr(&output));
        assert_eq!(parsed(&output)["status"], end);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_without_wait_only_queues_and_a_wait_can_time_out() {
    const ROUTE: &str = "/api/v1/servers/1/setup";
    let cli = Cli::new().await;
    cli.answer("POST", ROUTE, 202, setup("queued")).await;
    cli.answer("GET", ROUTE, 200, setup("running")).await;

    let output = cli.run(&["servers", "setup", "1", "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(cli.requests().await.len(), 1);

    let output = cli.run(&["servers", "setup", "1", "--wait", "--timeout", "1s", "--json"]);
    assert_eq!(code(&output), 7, "{}", stderr(&output));
    assert_eq!(parsed(&output)["status"], "queued");
}

#[tokio::test(flavor = "multi_thread")]
async fn backups_are_listed_per_service_with_their_runs() {
    let cli = Cli::new().await;
    let rule = json!({ "id": 2, "name": "nightly", "cron_expression": "0 3 * * *", "enabled": true });
    cli.answer("GET", "/api/v1/services/3/backups", 200, page(json!([rule])))
        .await;
    let runs = page(json!([backup_run(9, "succeeded")]));
    cli.answer("GET", "/api/v1/backups/2/runs", 200, runs).await;

    let output = cli.run(&["backups", "list", "3"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(stdout(&output).contains("nightly"));
    assert_eq!(parsed(&cli.run(&["backups", "runs", "2", "--json"]))[0]["id"], 9);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_wait_follows_the_run_it_queued() {
    const ROUTE: &str = "/api/v1/backups/2/runs";
    for (end, exit) in [("succeeded", 0), ("failed", 6), ("cancelled", 6)] {
        let cli = Cli::new().await;
        cli.answer("POST", "/api/v1/backups/2/run", 202, backup_run(9, "queued"))
            .await;
        // An older run that already succeeded must not end the wait.
        first(
            &cli,
            ROUTE,
            page(json!([backup_run(9, "running"), backup_run(8, "succeeded")])),
        )
        .await;
        cli.answer("GET", ROUTE, 200, page(json!([backup_run(9, end)]))).await;

        let output = cli.run(&["backups", "run", "2", "--wait", "--json"]);
        assert_eq!(code(&output), exit, "{}", stderr(&output));
        assert_eq!(parsed(&output)["status"], end);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_already_running_is_a_conflict_and_is_not_retried() {
    let cli = Cli::new().await;
    cli.answer("POST", "/api/v1/backups/2/run", 409, json!({ "message": "Busy." }))
        .await;

    assert_eq!(code(&cli.run(&["backups", "run", "2"])), 5);
    assert_eq!(cli.requests().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn docker_lists_show_short_ids_and_keep_whole_ones_in_json() {
    let cli = Cli::new().await;
    let id = "sha256:0123456789abcdef0123456789abcdef";
    for kind in ["containers", "images", "volumes", "networks"] {
        let item = json!({ "id": id, "name": format!("my-{kind}"), "tags": [format!("my-{kind}")] });
        let route = format!("/api/v1/servers/1/docker/{kind}");
        cli.answer("GET", &route, 200, ready(json!([item]))).await;
    }

    for (command, kind) in [
        ("ps", "containers"),
        ("images", "images"),
        ("volumes", "volumes"),
        ("networks", "networks"),
    ] {
        let table = cli.run(&["docker", command, "--server", "1"]);
        assert_eq!(code(&table), 0, "{}", stderr(&table));
        assert!(stdout(&table).contains(&format!("my-{kind}")), "{}", stdout(&table));
        assert!(!stdout(&table).contains("0123456789abc"));
        let output = cli.run(&["docker", command, "--server", "1", "--json"]);
        assert_eq!(parsed(&output)[0]["id"], id);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_host_and_a_missing_scope_fail() {
    let cli = Cli::new().await;
    let unavailable = json!({ "state": "unavailable", "reason": "SSH timed out." });
    cli.answer("GET", "/api/v1/servers/1/docker/containers", 200, unavailable)
        .await;
    cli.answer(
        "GET",
        "/api/v1/servers/2/docker/containers",
        403,
        json!({ "message": format!("No {TOKEN}") }),
    )
    .await;

    let output = cli.run(&["docker", "ps", "--server", "1", "--json"]);
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).contains("SSH timed out.") && stdout(&output).is_empty());

    let output = cli.run(&["docker", "ps", "--server", "2"]);
    assert_eq!(code(&output), 3);
    assert!(!stderr(&output).contains(TOKEN) && !stdout(&output).contains(TOKEN));
}

#[tokio::test(flavor = "multi_thread")]
async fn swarm_status_summarizes_the_nodes() {
    let cli = Cli::new().await;
    let body = json!({
        "syncing": false,
        "snapshot": {
            "server_id": 1,
            "error": null,
            "synced_at": "2026-01-01T00:00:00Z",
            "manager_reachable": true,
            "overview": {
                "status": { "state": "active", "active": true, "manager": true, "nodes": 1, "managers": 1 },
                "nodes": [{ "hostname": "node-a", "role": "manager", "status": "ready", "availability": "active", "leader": true }],
                "nodes_error": null,
            },
        },
    });
    cli.answer("GET", "/api/v1/servers/1/swarm", 200, body.clone()).await;

    let output = cli.run(&["swarm", "status", "--server", "1"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(stdout(&output).contains("state: active") && stdout(&output).contains("node-a"));
    assert_eq!(parsed(&cli.run(&["swarm", "status", "--server", "1", "--json"])), body);
}

#[tokio::test(flavor = "multi_thread")]
async fn swarm_status_before_and_after_a_failed_first_read() {
    let cli = Cli::new().await;
    let waiting = json!({ "snapshot": null, "syncing": true });
    cli.answer("GET", "/api/v1/servers/1/swarm", 202, waiting.clone()).await;
    let failed = json!({ "syncing": false, "snapshot": { "overview": null, "error": "Host unreachable." } });
    cli.answer("GET", "/api/v1/servers/2/swarm", 200, failed).await;

    let output = cli.run(&["swarm", "status", "--server", "1", "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(parsed(&output), waiting);

    let output = cli.run(&["swarm", "status", "--server", "2"]);
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).contains("Host unreachable."));
}
