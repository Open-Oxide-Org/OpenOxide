//! Deploying, waiting and retrying.

mod support;

use serde_json::{Value, json};
use support::{Cli, code, deployment, parsed, stderr, stdout};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

const DEPLOY: &str = "/api/v1/services/3/deployments";

async fn request_ids(cli: &Cli) -> Vec<String> {
    cli.requests()
        .await
        .iter()
        .filter(|request| request.url.path() == DEPLOY)
        .map(|request| {
            let body: Value = request.body_json().unwrap();
            body["request_id"].as_str().unwrap().to_string()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_retry_of_one_deploy_sends_the_same_request_id() {
    let cli = Cli::new().await;
    Mock::given(method("POST"))
        .and(path(DEPLOY))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&cli.server)
        .await;
    cli.answer("POST", DEPLOY, 202, deployment("queued")).await;

    let output = cli.run(&["deploy", "3", "--json"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(parsed(&output)["id"], 7);

    let ids = request_ids(&cli).await;
    assert_eq!(ids.len(), 3);
    assert!(ids.iter().all(|id| id == &ids[0] && !id.is_empty()), "{ids:?}");

    // A second deploy is a different request, unless the caller names it.
    cli.run(&["deploy", "3"]);
    cli.run(&["deploy", "3", "--request-id", "ci-42"]);
    let ids = request_ids(&cli).await;
    assert_ne!(ids[3], ids[0]);
    assert_eq!(ids[4], "ci-42");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conflict_is_not_retried() {
    let cli = Cli::new().await;
    cli.answer(
        "POST",
        DEPLOY,
        409,
        json!({ "code": "deployment_in_progress", "message": "Busy." }),
    )
    .await;
    assert_eq!(code(&cli.run(&["deploy", "3"])), 5);
    assert_eq!(cli.requests().await.len(), 1);
}

async fn waiting(end: &str) -> Cli {
    let cli = Cli::new().await;
    cli.answer("POST", DEPLOY, 202, deployment("queued")).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/deployments/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(deployment("running")))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&cli.server)
        .await;
    cli.answer("GET", "/api/v1/deployments/7", 200, deployment(end)).await;
    cli.answer(
        "GET",
        "/api/v1/deployments/7/logs",
        200,
        json!({ "text": "compiling\n", "offset": 10, "done": false }),
    )
    .await;
    cli
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_ends_with_the_deployment_and_keeps_logs_on_stderr() {
    for (end, exit) in [("succeeded", 0), ("failed", 6), ("cancelled", 6)] {
        let cli = waiting(end).await;
        let output = cli.run(&["deploy", "3", "--wait", "--json"]);
        assert_eq!(code(&output), exit, "{end}: {}", stderr(&output));
        assert_eq!(parsed(&output)["status"], end);
        assert!(stderr(&output).contains("compiling"));
        assert!(!stdout(&output).contains("compiling"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_gives_up_after_the_timeout() {
    let cli = waiting("running").await;
    let output = cli.run(&["deploy", "3", "--wait", "--timeout", "1s", "--json"]);
    assert_eq!(code(&output), 7, "{}", stderr(&output));
    assert_eq!(parsed(&output)["id"], 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn following_a_deployment_log_stops_when_it_is_done() {
    let cli = Cli::new().await;
    for (from, text, offset) in [("0", "one\n", 4), ("4", "two\n", 8), ("8", "", 8)] {
        Mock::given(method("GET"))
            .and(path("/api/v1/deployments/7/logs"))
            .and(wiremock::matchers::query_param("from", from))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "text": text, "offset": offset, "done": from != "0" })),
            )
            .mount(&cli.server)
            .await;
    }

    let output = cli.run(&["logs", "--deployment", "7", "-f"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(stdout(&output), "one\ntwo\n");
}
