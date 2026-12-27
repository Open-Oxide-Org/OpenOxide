use super::args::ApiArgs;
use super::stream::{check_error_lines, request_checked};
use super::{DockerApi, encode_query_public};
use crate::docker::{DockerError, DockerExitStatus, DockerOutput, DockerResult, DockerStreamEvent};
use std::path::Path;
use tokio::sync::mpsc;

pub async fn execute(api: &DockerApi, args: &[String], auth: Option<&str>) -> DockerResult<DockerOutput> {
    let (path, archive) = request_parts(args).await?;
    let payload = api
        .request_with_type_and_auth("POST", &path, Some(archive.into()), "application/x-tar", auth)
        .await?;
    check_error_lines(&payload)?;
    Ok(DockerOutput {
        status: crate::exec::ExecExitStatus::Api(200),
        stdout: String::from_utf8_lossy(&payload).into_owned(),
        stderr: String::new(),
    })
}

pub async fn execute_stream(
    api: &DockerApi,
    args: &[String],
    auth: Option<&str>,
    sender: mpsc::Sender<DockerStreamEvent>,
) -> DockerResult<DockerExitStatus> {
    let (path, archive) = request_parts(args).await?;
    let status = request_checked(api, &path, Some(archive.into()), "application/x-tar", auth, sender).await?;
    Ok(crate::exec::ExecExitStatus::Api(status))
}

async fn request_parts(args: &[String]) -> DockerResult<(String, Vec<u8>)> {
    let parsed = ApiArgs::parse(args)?;
    let context = parsed.positional(0)?;
    refuse_dockerignore(context, parsed.value("--file"))?;
    let mut query = Vec::new();
    let mut build_args = serde_json::Map::new();
    let mut labels = serde_json::Map::new();
    let mut cache_from = Vec::new();
    for (flag, value) in parsed.flags() {
        let (key, pair) = value.split_once('=').unwrap_or((value, ""));
        match flag {
            "--tag" => query.push(format!("t={}", encode_query_public(value))),
            "--file" => query.push(format!("dockerfile={}", encode_query_public(value))),
            "--target" => query.push(format!("target={}", encode_query_public(value))),
            "--platform" => query.push(format!("platform={}", encode_query_public(value))),
            "--cache-from" => cache_from.push(value),
            "--build-arg" => {
                build_args.insert(key.into(), serde_json::json!(pair));
            }
            "--label" => {
                labels.insert(key.into(), serde_json::json!(pair));
            }
            // Only changes how the CLI draws the output.
            "--progress" | "--no-cache" | "--pull" => {}
            other => return Err(error(format!("unmapped build flag {other}"))),
        }
    }
    for (name, value) in [
        (
            "cachefrom",
            (!cache_from.is_empty()).then(|| serde_json::json!(cache_from)),
        ),
        (
            "buildargs",
            (!build_args.is_empty()).then_some(serde_json::Value::Object(build_args)),
        ),
        (
            "labels",
            (!labels.is_empty()).then_some(serde_json::Value::Object(labels)),
        ),
    ] {
        if let Some(value) = value {
            query.push(format!("{name}={}", encode_query_public(&value.to_string())));
        }
    }
    query.push(format!("nocache={}", parsed.has("--no-cache")));
    query.push(format!("pull={}", parsed.has("--pull")));
    query.push("forcerm=true".into());
    let archive = tokio::process::Command::new("tar")
        .args(["-C", context, "-cf", "-", "."])
        .output()
        .await?;
    if !archive.status.success() {
        return Err(error(format!(
            "failed to archive build context: {}",
            String::from_utf8_lossy(&archive.stderr)
        )));
    }
    Ok((format!("/build?{}", query.join("&")), archive.stdout))
}

/// The whole context is sent, so ignored files (often secrets) would end up in the image.
fn refuse_dockerignore(context: &str, dockerfile: Option<&str>) -> DockerResult<()> {
    let context = Path::new(context);
    let specific = dockerfile.map(|file| context.join(format!("{file}.dockerignore")));
    if context.join(".dockerignore").exists() || specific.is_some_and(|path| path.exists()) {
        return Err(error(
            "Docker Engine API mode does not apply .dockerignore; build without `.api()`",
        ));
    }
    Ok(())
}

fn error(message: impl Into<String>) -> DockerError {
    DockerError::Docker(message.into())
}
