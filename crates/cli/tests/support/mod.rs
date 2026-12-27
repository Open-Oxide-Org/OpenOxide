//! Runs the built `openoxide` binary against a mock panel, with its own config directory.
// Each test file uses its own share of these helpers.
#![allow(dead_code)]

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub const TOKEN: &str = "oxo_test_secret_token_123";

pub struct Cli {
    pub server: MockServer,
    pub config: TempDir,
}

impl Cli {
    pub async fn new() -> Self {
        Self {
            server: MockServer::start().await,
            config: tempfile::tempdir().unwrap(),
        }
    }

    /// Answers `verb route` with `status` and `body`.
    pub async fn answer(&self, verb: &str, route: &str, status: u16, body: Value) {
        Mock::given(method(verb))
            .and(path(route))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    /// Without any `OPENOXIDE_*` credentials.
    pub fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_openoxide"));
        command
            .args(arguments)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("OPENOXIDE_CONFIG_DIR", self.config.path())
            .env("OPENOXIDE_POLL_MS", "20")
            .stdin(Stdio::null());
        command
    }

    /// With the credentials a CI job would pass.
    pub fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments)
            .env("OPENOXIDE_URL", self.server.uri())
            .env("OPENOXIDE_TOKEN", TOKEN)
            .output()
            .unwrap()
    }

    pub async fn requests(&self) -> Vec<wiremock::Request> {
        self.server.received_requests().await.unwrap()
    }
}

pub fn pipe(mut command: Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

pub fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Stdout as one JSON document, which is all `--json` may write there.
pub fn parsed(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("not JSON: {}\n{}", stdout(output), stderr(output)))
}

pub fn me() -> Value {
    json!({
        "user": { "id": 1, "name": "Ada", "email": "ada@example.com" },
        "workspace": { "id": 1, "name": "Personal" },
        "scopes": ["read", "deploy"],
        "expires_at": null,
    })
}

pub fn page(results: Value) -> Value {
    json!({ "results": results, "next_page_token": null })
}

pub fn deployment(status: &str) -> Value {
    let done = !matches!(status, "queued" | "running");
    json!({ "id": 7, "service_id": 3, "status": status, "done": done, "logs": "build log" })
}
