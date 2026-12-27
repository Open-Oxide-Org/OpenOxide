//! Dispatches one CLI argument list over the Engine API and answers in the CLI's shape.

use super::args::ApiArgs;
use super::mapping::{ResponseShape, encode_path, request_for};
use super::rows::{self, RowKind};
use super::stream::{check_error_lines, demux, request_checked};
use super::{DockerApi, build, exec, mutations};
use crate::docker::{DockerError, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent, decode};
use tokio::sync::mpsc;

fn command(args: &[String]) -> (&str, &str) {
    let word = |index: usize| args.get(index).map(String::as_str).unwrap_or_default();
    (word(0), word(1))
}

/// Whether running the command again cannot create or change anything twice.
pub fn is_repeatable(args: &[String]) -> bool {
    matches!(
        command(args),
        (_, "ls" | "ps" | "inspect" | "history" | "logs" | "pull") | ("info" | "version" | "images", _)
    )
}

/// Everything that can be refused without asking the daemon.
fn check(args: &[String]) -> DockerResult<Option<ApiArgs>> {
    // `swarm update` is patched onto the live spec and rejects unknown flags itself.
    if command(args) == ("swarm", "update") {
        return Ok(None);
    }
    let parsed = ApiArgs::parse(args)?;
    if let Some(format) = parsed.value("--format")
        && !matches!(format, "json" | "{{json .}}")
    {
        return Err(error("Docker Engine API mode answers in JSON only, not Go templates"));
    }
    let waits = matches!(command(args), ("service", "update" | "scale" | "rollback"));
    if (waits || command(args) == ("container", "run")) && !parsed.has("--detach") {
        return Err(error(format!(
            "Docker Engine API mode does not wait for `docker {}` to finish; add .detach()",
            args[..2].join(" ")
        )));
    }
    Ok(Some(parsed))
}

fn done(stdout: impl Into<String>) -> DockerOutput {
    DockerOutput {
        status: crate::exec::ExecExitStatus::Api(200),
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

fn lossy(payload: &[u8]) -> String {
    String::from_utf8_lossy(payload).into_owned()
}

pub async fn execute(api: &DockerApi, args: &[String], auth: Option<&str>) -> DockerResult<DockerOutput> {
    let parsed = check(args)?;
    if mutations::handles(args) {
        return mutations::execute(api, args, auth).await;
    }
    let Some(parsed) = parsed else {
        return Err(error("unsupported Docker command"));
    };
    match command(args) {
        ("container", "exec") => return exec::execute(api, args).await,
        ("image", "build") => return build::execute(api, args, auth).await,
        ("container", "stats") if parsed.has("--no-stream") => return stats(api, &parsed).await,
        _ => {}
    }

    // A filtered task list is empty, not an error, for something that does not exist.
    if let (kind @ ("service" | "node"), "ps") = command(args) {
        let id = encode_path(parsed.positional(0)?);
        api.request("GET", &format!("/{kind}s/{id}"), None).await?;
    }

    let mut request = request_for(args)?;
    if let Some(body) = request.body.as_mut() {
        read_env_files(body).await?;
    }
    let (name, action) = command(args);
    let registry = name == "image" && matches!(action, "pull" | "push");
    // The daemon refuses a push that carries no auth header at all; `e30=` is `{}`.
    let auth = registry
        .then(|| auth.or((action == "push").then_some("e30=")))
        .flatten();
    let payload = api
        .request_with_auth(
            request.method,
            &request.path,
            request.body.map(|body| body.to_string().into()),
            auth,
        )
        .await?;

    let stdout = match (name, action) {
        (_, "ls") | ("images", _) => {
            let kind = RowKind::of(name).ok_or_else(|| error("unknown list"))?;
            rows::list(kind, &payload, &parsed)?
        }
        ("service" | "node", "ps") => rows::tasks(api, &payload, &parsed).await?,
        ("image", "pull" | "push") => {
            check_error_lines(&payload)?;
            lossy(&payload)
        }
        ("container", "port") => rows::ports(&payload)?,
        ("container", "wait") => {
            let answer: serde_json::Value = decode(&payload)?;
            if let Some(message) = answer["Error"]["Message"].as_str() {
                return Err(error(message));
            }
            answer["StatusCode"]
                .as_i64()
                .ok_or_else(|| error("Docker wait returned no StatusCode"))?
                .to_string()
        }
        ("container" | "service", "logs") => {
            let (stdout, stderr) = demux(&payload);
            return Ok(DockerOutput {
                stderr: lossy(&stderr),
                ..done(lossy(&stdout))
            });
        }
        _ => match request.response_shape {
            ResponseShape::Array => format!("[{}]", lossy(&payload)),
            ResponseShape::Raw => lossy(&payload),
            ResponseShape::CreatedId => {
                let created: serde_json::Value = decode(&payload)?;
                let id = created["Id"]
                    .as_str()
                    .or_else(|| created["ID"].as_str())
                    .or_else(|| created["Name"].as_str())
                    .ok_or_else(|| error("Docker create response did not include an Id or Name"))?;
                if request.start_created {
                    api.request("POST", &format!("/containers/{id}/start"), None).await?;
                }
                id.to_owned()
            }
        },
    };
    Ok(done(stdout))
}

pub async fn execute_stream(
    api: &DockerApi,
    args: &[String],
    auth: Option<&str>,
    sender: mpsc::Sender<DockerStreamEvent>,
) -> DockerResult<DockerExitStatus> {
    let parsed = check(args)?;
    let status = match command(args) {
        ("container", "exec") => return exec::execute_stream(api, args, sender).await,
        ("image", "build") => return build::execute_stream(api, args, auth, sender).await,
        ("image", action @ ("pull" | "push")) => {
            let request = request_for(args)?;
            let auth = auth.or((action == "push").then_some("e30="));
            request_checked(api, &request.path, None, "application/json", auth, sender).await?
        }
        ("container" | "service", "logs") | ("system", "events") => stream(api, args, sender).await?,
        ("container", "stats") if parsed.is_some_and(|parsed| !parsed.has("--no-stream")) => {
            stream(api, args, sender).await?
        }
        _ => {
            let output = execute(api, args, auth).await?;
            let _ = sender.send(DockerStreamEvent::Stdout(output.stdout.into_bytes())).await;
            200
        }
    };
    Ok(crate::exec::ExecExitStatus::Api(status))
}

async fn stream(api: &DockerApi, args: &[String], sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<u16> {
    let request = request_for(args)?;
    api.request_stream(request.method, &request.path, None, sender).await
}

async fn stats(api: &DockerApi, args: &ApiArgs) -> DockerResult<DockerOutput> {
    let mut rows = String::new();
    for id in args.positionals() {
        let path = format!("/containers/{}/stats?stream=false", encode_path(id));
        rows.push_str(&rows::stats(&api.request("GET", &path, None).await?)?);
    }
    if rows.is_empty() {
        return Err(error("a resource identifier is required"));
    }
    Ok(done(rows))
}

async fn read_env_files(body: &mut serde_json::Value) -> DockerResult<()> {
    let Some(files) = body
        .as_object_mut()
        .and_then(|object| object.remove("__openoxide_env_files"))
    else {
        return Ok(());
    };
    let mut from_files = Vec::new();
    for file in files.as_array().into_iter().flatten().filter_map(|file| file.as_str()) {
        let content = tokio::fs::read_to_string(file).await?;
        from_files.extend(
            content
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(|line| serde_json::json!(line)),
        );
    }
    // Explicit `--env` flags come last so they win, as with the CLI.
    if let Some(env) = body["Env"].as_array_mut() {
        env.splice(0..0, from_files);
    }
    Ok(())
}

fn error(message: impl Into<String>) -> DockerError {
    DockerError::Docker(message.into())
}
