use super::DockerApi;
use super::args::ApiArgs;
use super::mapping::encode_path;
use super::stream::demux;
use crate::docker::{DockerError, DockerOutput, DockerResult, decode};
use std::time::Duration;

struct Created {
    id: String,
    tty: bool,
    detach: bool,
}

pub async fn execute(api: &DockerApi, args: &[String]) -> DockerResult<DockerOutput> {
    let exec = create(api, args).await?;
    let payload = api
        .request("POST", &format!("/exec/{}/start", exec.id), Some(start_body(&exec)))
        .await?;
    let (stdout, stderr) = if exec.tty {
        (payload.to_vec(), Vec::new())
    } else {
        demux(&payload)
    };
    let output = DockerOutput {
        status: crate::exec::ExecExitStatus::Api(200),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    };
    if !exec.detach {
        check_exit(api, &exec.id, || output.combined_output()).await?;
    }
    Ok(output)
}

pub async fn execute_stream(
    api: &DockerApi,
    args: &[String],
    sender: tokio::sync::mpsc::Sender<crate::docker::DockerStreamEvent>,
) -> DockerResult<crate::docker::DockerExitStatus> {
    let exec = create(api, args).await?;
    let status = api
        .request_stream(
            "POST",
            &format!("/exec/{}/start", exec.id),
            Some(start_body(&exec)),
            sender.clone(),
        )
        .await?;
    // A consumer that walked away leaves the command running, with no exit code to read.
    if !exec.detach && !sender.is_closed() {
        check_exit(api, &exec.id, || "streamed command failed".into()).await?;
    }
    Ok(crate::exec::ExecExitStatus::Api(status))
}

fn start_body(exec: &Created) -> bytes::Bytes {
    serde_json::json!({"Detach": exec.detach, "Tty": exec.tty})
        .to_string()
        .into()
}

/// The start response says nothing about how the command ended.
async fn check_exit(api: &DockerApi, id: &str, stderr: impl Fn() -> String) -> DockerResult<()> {
    for _ in 0..100 {
        let state: serde_json::Value = api.get_json(&format!("/exec/{id}/json")).await?;
        if state["Running"].as_bool() != Some(true) {
            return match state["ExitCode"].as_i64() {
                Some(0) => Ok(()),
                Some(code) => Err(DockerError::CommandFailed {
                    code: i32::try_from(code).ok(),
                    stderr: stderr(),
                }),
                None => Err(api_error("Docker exec inspect returned no ExitCode")),
            };
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(api_error("Docker exec closed its output but is still running"))
}

async fn create(api: &DockerApi, args: &[String]) -> DockerResult<Created> {
    let parsed = ApiArgs::parse(args)?;
    let container = encode_path(parsed.positional(0)?);
    if parsed.trailing().is_empty() {
        return Err(api_error("container exec requires a command"));
    }
    let tty = parsed.has("--tty");
    let mut create = serde_json::json!({
        "AttachStdin": false,
        "AttachStdout": true,
        "AttachStderr": true,
        "Tty": tty,
        "Cmd": parsed.trailing(),
        "Env": parsed.values("--env").collect::<Vec<_>>(),
    });
    if let Some(user) = parsed.value("--user") {
        create["User"] = serde_json::json!(user);
    }
    if let Some(workdir) = parsed.value("--workdir") {
        create["WorkingDir"] = serde_json::json!(workdir);
    }
    let payload = api
        .request(
            "POST",
            &format!("/containers/{container}/exec"),
            Some(create.to_string().into()),
        )
        .await?;
    let id = decode::<serde_json::Value>(&payload)?["Id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| api_error("Docker exec create returned no Id"))?;
    Ok(Created {
        id,
        tty,
        detach: parsed.has("--detach"),
    })
}

fn api_error(message: impl Into<String>) -> DockerError {
    DockerError::Docker(message.into())
}
