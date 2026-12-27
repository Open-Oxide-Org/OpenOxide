//! Logging in, saved contexts, and keeping the token to itself.

mod support;

use std::os::unix::fs::PermissionsExt;

use serde_json::json;
use support::{Cli, TOKEN, code, me, parsed, pipe, stderr, stdout};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, ResponseTemplate};

async fn panel() -> Cli {
    let cli = Cli::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/me"))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(me()))
        .mount(&cli.server)
        .await;
    cli.answer(
        "GET",
        "/api/v1/version",
        200,
        json!({ "version": "v1.2.3", "api_version": "v1" }),
    )
    .await;
    cli
}

fn login(cli: &Cli) -> std::process::Output {
    let url = cli.server.uri();
    pipe(
        cli.command(&["login", "--url", &url, "--token-stdin", "--name", "home", "--json"]),
        &format!("{TOKEN}\n"),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn login_saves_an_owner_only_token_that_later_commands_use() {
    let cli = panel().await;
    let output = login(&cli);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert_eq!(parsed(&output)["context"], "home");

    let credentials = cli.config.path().join("credentials.toml");
    let mode = std::fs::metadata(&credentials).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(std::fs::read_to_string(&credentials).unwrap().contains(TOKEN));
    assert!(
        !std::fs::read_to_string(cli.config.path().join("config.toml"))
            .unwrap()
            .contains(TOKEN)
    );

    let whoami = cli.command(&["whoami"]).output().unwrap();
    assert_eq!(code(&whoami), 0, "{}", stderr(&whoami));
    assert!(stdout(&whoami).contains("ada@example.com"));

    let contexts = cli.command(&["context", "list", "--json"]).output().unwrap();
    assert_eq!(parsed(&contexts)[0]["logged_in"], true);

    let status = cli.command(&["status", "--json"]).output().unwrap();
    assert_eq!(parsed(&status)["panel"]["version"], "v1.2.3");

    assert_eq!(code(&cli.command(&["logout"]).output().unwrap()), 0);
    assert_eq!(code(&cli.command(&["whoami"]).output().unwrap()), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_is_never_printed_even_when_the_panel_echoes_it() {
    let cli = panel().await;
    cli.answer(
        "GET",
        "/api/v1/projects",
        500,
        json!({ "message": format!("bad token {TOKEN}") }),
    )
    .await;
    let mut outputs = vec![login(&cli)];
    for arguments in [
        &["whoami"][..],
        &["whoami", "--json"],
        &["status"],
        &["context", "list"],
        &["projects", "list"],
    ] {
        outputs.push(cli.command(arguments).output().unwrap());
    }
    for output in outputs {
        assert!(!stdout(&output).contains(TOKEN), "{}", stdout(&output));
        assert!(!stderr(&output).contains(TOKEN), "{}", stderr(&output));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_token_is_not_sent_to_another_url() {
    let cli = panel().await;
    assert_eq!(code(&login(&cli)), 0);
    let other = Cli::new().await;

    let output = cli
        .command(&["whoami"])
        .env("OPENOXIDE_URL", other.server.uri())
        .output()
        .unwrap();
    assert_eq!(code(&output), 3, "{}", stderr(&output));
    assert!(other.requests().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_token_is_not_saved() {
    let cli = panel().await;
    let url = cli.server.uri();
    cli.answer("GET", "/api/v1/me", 401, json!({ "message": "Unauthenticated." }))
        .await;

    let output = pipe(cli.command(&["login", "--url", &url, "--token-stdin"]), "wrong\n");
    assert_ne!(code(&output), 0);
    assert!(!cli.config.path().join("credentials.toml").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_token_is_not_an_argument() {
    let cli = panel().await;
    let output = cli.run(&["login", "--token", "abc"]);
    assert_eq!(code(&output), 2);
}
