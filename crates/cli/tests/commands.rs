//! Output, exit codes and confirmations.

mod support;

use serde_json::json;
use support::{Cli, code, page, parsed, pipe, stderr, stdout};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, ResponseTemplate};

fn service(id: u64) -> serde_json::Value {
    json!({ "id": id, "project_id": 1, "config": { "name": "web", "kind": "app" }, "runtime": { "status": "running" } })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_follows_every_page_and_prints_only_json() {
    let cli = Cli::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/projects"))
        .and(query_param("page_token", "next"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page(json!([{ "id": 1, "name": "one" }]))))
        .with_priority(1)
        .mount(&cli.server)
        .await;
    cli.answer(
        "GET",
        "/api/v1/projects",
        200,
        json!({ "results": [{ "id": 2, "name": "two" }], "next_page_token": "next" }),
    )
    .await;

    let output = cli.run(&["projects", "list", "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(
        parsed(&output),
        json!([{ "id": 2, "name": "two" }, { "id": 1, "name": "one" }])
    );

    let table = cli.run(&["projects", "list"]);
    assert!(stdout(&table).starts_with("ID"), "{}", stdout(&table));
}

#[tokio::test(flavor = "multi_thread")]
async fn api_errors_map_to_exit_codes_and_leave_stdout_empty() {
    for (status, exit) in [(401, 3), (403, 3), (404, 4), (409, 5), (422, 1), (500, 1)] {
        let cli = Cli::new().await;
        cli.answer(
            "GET",
            "/api/v1/services/3",
            status,
            json!({ "code": "nope", "message": "Refused.", "errors": { "name": ["Too long."] } }),
        )
        .await;
        let output = cli.run(&["services", "get", "3", "--json"]);
        assert_eq!(code(&output), exit, "{status}: {}", stderr(&output));
        assert_eq!(stdout(&output), "");
        assert!(stderr(&output).contains("Refused."));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_errors_exit_with_two_and_missing_credentials_with_three() {
    let cli = Cli::new().await;
    assert_eq!(code(&cli.run(&["deploy"])), 2);
    assert_eq!(code(&cli.run(&["deploy", "3", "--timeout", "soon"])), 2);
    assert_eq!(code(&cli.run(&["services", "get", "web"])), 2);
    assert_eq!(code(&cli.command(&["projects", "list"]).output().unwrap()), 3);
    assert!(cli.requests().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_is_found_by_project_environment_and_name() {
    let cli = Cli::new().await;
    cli.answer(
        "GET",
        "/api/v1/projects",
        200,
        page(json!([{ "id": 1, "name": "Shop", "slug": "shop" }])),
    )
    .await;
    cli.answer(
        "GET",
        "/api/v1/projects/1/environments",
        200,
        page(json!([{ "id": 4, "name": "production" }])),
    )
    .await;
    cli.answer("GET", "/api/v1/services", 200, page(json!([service(3)])))
        .await;
    cli.answer("GET", "/api/v1/services/3", 200, service(3)).await;

    let output = cli.run(&["services", "get", "shop/production/web", "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(parsed(&output)["id"], 3);
    assert_eq!(code(&cli.run(&["services", "get", "shop/staging/web"])), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ambiguous_name_is_not_guessed() {
    let cli = Cli::new().await;
    let twins = json!([{ "id": 1, "name": "Shop" }, { "id": 2, "name": "Shop" }]);
    cli.answer("GET", "/api/v1/projects", 200, page(twins)).await;

    let output = cli.run(&["projects", "delete", "Shop", "--yes"]);
    assert_eq!(code(&output), 5, "{}", stderr(&output));
    assert!(
        cli.requests()
            .await
            .iter()
            .all(|request| request.method.as_str() == "GET")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_without_a_terminal_needs_yes() {
    let cli = Cli::new().await;
    Mock::given(method("DELETE"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&cli.server)
        .await;

    for arguments in [
        &["services", "delete", "3"][..],
        &["projects", "delete", "1"],
        &["domains", "remove", "9"],
    ] {
        let output = cli.run(arguments);
        assert_eq!(code(&output), 2, "{}", stderr(&output));
        assert!(stderr(&output).contains("--yes"));
    }
    assert!(cli.requests().await.is_empty());

    let output = cli.run(&["services", "delete", "3", "--yes", "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(parsed(&output)["deleted"], true);
    assert_eq!(cli.requests().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn env_round_trips_through_a_file_and_writes_never_echo_values() {
    let cli = Cli::new().await;
    let variables = json!({ "PLAIN": "abc", "QUOTED": "a b \"c\" $d\nnext\\n" });
    cli.answer(
        "GET",
        "/api/v1/services/3/variables",
        200,
        json!({ "keys": ["PLAIN", "QUOTED"], "variables": variables }),
    )
    .await;
    cli.answer(
        "PATCH",
        "/api/v1/services/3/variables",
        200,
        json!({ "keys": ["PLAIN", "QUOTED"], "variables": variables }),
    )
    .await;

    let file = cli.config.path().join("app.env");
    let file = file.to_str().unwrap();
    assert_eq!(code(&cli.run(&["env", "pull", "3", "--file", file])), 0);
    let output = cli.run(&["env", "push", "3", "--file", file, "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(parsed(&output), json!({ "keys": ["PLAIN", "QUOTED"] }));

    let requests = cli.requests().await;
    let sent: serde_json::Value = requests.last().unwrap().body_json().unwrap();
    assert_eq!(sent, json!({ "variables": variables }));

    // Overwriting a file and dropping variables both ask first.
    assert_eq!(code(&cli.run(&["env", "pull", "3", "--file", file])), 2);
    assert_eq!(code(&cli.run(&["env", "push", "3", "--file", file, "--replace"])), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn env_values_need_the_secrets_scope() {
    let cli = Cli::new().await;
    cli.answer("GET", "/api/v1/services/3/variables", 200, json!({ "keys": ["A"] }))
        .await;
    assert_eq!(code(&cli.run(&["env", "pull", "3"])), 3);
    assert_eq!(stdout(&cli.run(&["env", "list", "3"])), "A\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_env_file_is_reported_without_its_content() {
    let cli = Cli::new().await;
    let file = cli.config.path().join("bad.env");
    std::fs::write(&file, "A=1\nhunter2-secret\n").unwrap();
    let output = cli.run(&["env", "push", "3", "--file", file.to_str().unwrap()]);
    assert_eq!(code(&output), 2);
    assert!(stderr(&output).contains("Line 2"));
    assert!(!stderr(&output).contains("hunter2"));
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_panel_commands_are_forwarded_to_the_wrapper() {
    let cli = Cli::new().await;
    let directory = cli.config.path();
    // The stand-in wrapper is `sh`, which reads the command name as its script. Executing a file
    // this test had just written could fail with `Text file busy`.
    std::os::unix::fs::symlink("/bin/sh", directory.join("openoxide-panel")).unwrap();
    let path = format!("{}:/usr/bin:/bin", directory.display());

    for name in ["reset-password", "user:list", "server:list"] {
        std::fs::write(directory.join(name), format!("echo {name} \"$@\"\ncat\nexit 3\n")).unwrap();
        let mut command = cli.command(&[name, "a@example.com", "--password-stdin"]);
        command.env("PATH", &path).current_dir(directory);
        let output = pipe(command, "piped\n");
        assert_eq!(code(&output), 3, "{}", stderr(&output));
        assert_eq!(
            stdout(&output),
            format!("{name} a@example.com --password-stdin\npiped\n")
        );
        assert!(stderr(&output).contains("deprecated"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_panel_command_off_the_panel_host_says_so() {
    let cli = Cli::new().await;
    let output = cli
        .command(&["panel", "status"])
        .env("PATH", cli.config.path())
        .output()
        .unwrap();
    assert_eq!(code(&output), 4, "{}", stderr(&output));
}
