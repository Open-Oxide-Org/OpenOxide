use super::DockerApi;
use super::args::ApiArgs;
use super::mapping::encode_path;
use crate::docker::core::types::duration::NANOS_PER_SECOND;
use crate::docker::{DockerError, DockerOutput, DockerResult};

pub fn handles(args: &[String]) -> bool {
    matches!(
        (args.first().map(String::as_str), args.get(1).map(String::as_str)),
        (Some("service"), Some("update" | "scale" | "rollback"))
            | (Some("node"), Some("update" | "promote" | "demote"))
            | (Some("swarm"), Some("update"))
    )
}

pub async fn execute(api: &DockerApi, args: &[String], auth: Option<&str>) -> DockerResult<DockerOutput> {
    match (args.first().map(String::as_str), args.get(1).map(String::as_str)) {
        (Some("service"), Some("update")) => service_update(api, args, auth).await,
        (Some("service"), Some("scale")) => service_scale(api, args).await,
        (Some("service"), Some("rollback")) => service_rollback(api, args).await,
        (Some("node"), Some("update" | "promote" | "demote")) => node_update(api, args).await,
        (Some("swarm"), Some("update")) => swarm_update(api, args).await,
        _ => Err(error("unsupported Docker mutation")),
    }
}

/// The update must carry the version it was read at, so it cannot be mapped without a read first.
async fn swarm_update(api: &DockerApi, args: &[String]) -> DockerResult<DockerOutput> {
    let object: serde_json::Value = api.get_json("/swarm").await?;
    let version = object["Version"]["Index"]
        .as_u64()
        .ok_or_else(|| error("swarm has no Version.Index"))?;
    let mut spec = object.get("Spec").cloned().ok_or_else(|| error("swarm has no Spec"))?;
    patch_swarm_spec(&mut spec, args)?;
    let payload = api
        .request(
            "POST",
            &format!("/swarm/update?version={version}"),
            Some(serde_json::to_vec(&spec).unwrap().into()),
        )
        .await?;
    Ok(output(payload))
}

/// Applies `docker swarm update` flags, as `--flag value` or `--flag=value`, to a `SwarmSpec`.
pub fn patch_swarm_spec(spec: &mut serde_json::Value, args: &[String]) -> DockerResult<()> {
    let mut rest = args.iter().skip(2);
    while let Some(arg) = rest.next() {
        let (flag, value) = match arg.split_once('=') {
            Some((flag, value)) => (flag, value),
            None => (
                arg.as_str(),
                rest.next().ok_or_else(|| error("flag needs a value"))?.as_str(),
            ),
        };
        let duration = || match parse_duration_ns(value)? {
            0 => Err(error("invalid duration")),
            nanos => Ok(serde_json::json!(nanos)),
        };
        match flag {
            "--autolock" => spec["EncryptionConfig"]["AutoLockManagers"] = serde_json::json!(value == "true"),
            "--task-history-limit" => spec["Orchestration"]["TaskHistoryRetentionLimit"] = number(value)?,
            "--cert-expiry" => spec["CAConfig"]["NodeCertExpiry"] = duration()?,
            "--snapshot-interval" => spec["Raft"]["SnapshotInterval"] = number(value)?,
            "--dispatcher-heartbeat" => spec["Dispatcher"]["HeartbeatPeriod"] = duration()?,
            _ => return Err(error(format!("unsupported swarm update flag {flag}"))),
        }
    }
    Ok(())
}

async fn service_update(api: &DockerApi, args: &[String], auth: Option<&str>) -> DockerResult<DockerOutput> {
    let parsed = ApiArgs::parse(args)?;
    let id = parsed.positional(0)?;
    let auth = if parsed.has("--with-registry-auth") {
        Some(auth.ok_or_else(|| error("--with-registry-auth needs a `.login().api()` on this client first"))?)
    } else {
        None
    };
    let (version, mut spec) = inspect_spec(api, "services", id).await?;
    for (flag, value) in parsed.flags() {
        match flag {
            "--image" => spec["TaskTemplate"]["ContainerSpec"]["Image"] = serde_json::json!(value),
            "--replicas" => spec["Mode"]["Replicated"]["Replicas"] = number(value)?,
            "--env-add" => {
                let env = &mut spec["TaskTemplate"]["ContainerSpec"]["Env"];
                remove_prefixed(env, value.split_once('=').map_or(value, |(key, _)| key));
                add_array(env, value.to_owned());
            }
            "--env-rm" => remove_prefixed(&mut spec["TaskTemplate"]["ContainerSpec"]["Env"], value),
            "--label-add" => set_pair(&mut spec["Labels"], value)?,
            "--label-rm" => {
                if let Some(map) = spec["Labels"].as_object_mut() {
                    map.remove(value);
                }
            }
            "--limit-memory" => {
                spec["TaskTemplate"]["Resources"]["Limits"]["MemoryBytes"] = serde_json::json!(parse_bytes(value)?)
            }
            "--update-parallelism" => spec["UpdateConfig"]["Parallelism"] = number(value)?,
            "--update-delay" => spec["UpdateConfig"]["Delay"] = serde_json::json!(parse_duration_ns(value)?),
            "--force" => {
                let current = spec["TaskTemplate"]["ForceUpdate"].as_u64().unwrap_or(0);
                spec["TaskTemplate"]["ForceUpdate"] = serde_json::json!(current + 1);
            }
            "--detach" | "--with-registry-auth" => {}
            other => return Err(error(format!("unmapped service update flag {other}"))),
        }
    }
    update(api, "services", id, version, spec, None, auth).await
}

async fn service_scale(api: &DockerApi, args: &[String]) -> DockerResult<DockerOutput> {
    let parsed = ApiArgs::parse(args)?;
    let targets = parsed
        .positionals()
        .iter()
        .map(|item| {
            let (id, replicas) = item
                .split_once('=')
                .ok_or_else(|| error("service scale expects SERVICE=REPLICAS"))?;
            Ok((id, number(replicas)?))
        })
        .collect::<DockerResult<Vec<_>>>()?;
    let mut last = None;
    for (id, replicas) in targets {
        let (version, mut spec) = inspect_spec(api, "services", id).await?;
        spec["Mode"]["Replicated"]["Replicas"] = replicas;
        last = Some(update(api, "services", id, version, spec, None, None).await?);
    }
    last.ok_or_else(|| error("service scale requires at least one service"))
}

async fn service_rollback(api: &DockerApi, args: &[String]) -> DockerResult<DockerOutput> {
    let parsed = ApiArgs::parse(args)?;
    let id = parsed.positional(0)?;
    let (version, spec) = inspect_spec(api, "services", id).await?;
    update(api, "services", id, version, spec, Some("rollback=previous"), None).await
}

async fn node_update(api: &DockerApi, args: &[String]) -> DockerResult<DockerOutput> {
    let parsed = ApiArgs::parse(args)?;
    let id = parsed.positional(0)?;
    let (version, mut spec) = inspect_spec(api, "nodes", id).await?;
    match args.get(1).map(String::as_str) {
        Some("promote") => spec["Role"] = serde_json::json!("manager"),
        Some("demote") => spec["Role"] = serde_json::json!("worker"),
        _ => {}
    }
    for (flag, value) in parsed.flags() {
        match flag {
            "--availability" => spec["Availability"] = serde_json::json!(value),
            "--role" => spec["Role"] = serde_json::json!(value),
            "--label-add" => {
                let (key, value) = value.split_once('=').unwrap_or((value, ""));
                if !spec["Labels"].is_object() {
                    spec["Labels"] = serde_json::json!({});
                }
                spec["Labels"][key] = serde_json::json!(value);
            }
            "--label-rm" => {
                if let Some(map) = spec["Labels"].as_object_mut() {
                    map.remove(value);
                }
            }
            other => return Err(error(format!("unmapped node update flag {other}"))),
        }
    }
    update(api, "nodes", id, version, spec, None, None).await
}

async fn inspect_spec(api: &DockerApi, kind: &str, id: &str) -> DockerResult<(u64, serde_json::Value)> {
    let object: serde_json::Value = api.get_json(&format!("/{kind}/{}", encode_path(id))).await?;
    let version = object["Version"]["Index"]
        .as_u64()
        .ok_or_else(|| error("Docker object has no Version.Index"))?;
    let spec = object
        .get("Spec")
        .cloned()
        .ok_or_else(|| error("Docker object has no Spec"))?;
    Ok((version, spec))
}

async fn update(
    api: &DockerApi,
    kind: &str,
    id: &str,
    version: u64,
    spec: serde_json::Value,
    extra: Option<&str>,
    auth: Option<&str>,
) -> DockerResult<DockerOutput> {
    let suffix = extra.map(|value| format!("&{value}")).unwrap_or_default();
    let payload = api
        .request_with_auth(
            "POST",
            &format!("/{kind}/{}/update?version={version}{suffix}", encode_path(id)),
            Some(serde_json::to_vec(&spec).unwrap().into()),
            auth,
        )
        .await?;
    Ok(output(payload))
}

fn output(payload: bytes::Bytes) -> DockerOutput {
    DockerOutput {
        status: crate::exec::ExecExitStatus::Api(200),
        stdout: String::from_utf8_lossy(&payload).into_owned(),
        stderr: String::new(),
    }
}

fn add_array(target: &mut serde_json::Value, value: String) {
    if !target.is_array() {
        *target = serde_json::json!([]);
    }
    target.as_array_mut().unwrap().push(serde_json::json!(value));
}
fn remove_prefixed(target: &mut serde_json::Value, key: &str) {
    if let Some(values) = target.as_array_mut() {
        values.retain(|value| {
            !value
                .as_str()
                .is_some_and(|value| value == key || value.starts_with(&format!("{key}=")))
        });
    }
}
fn set_pair(target: &mut serde_json::Value, pair: &str) -> DockerResult<()> {
    let (key, value) = pair.split_once('=').ok_or_else(|| error("expected KEY=VALUE"))?;
    if !target.is_object() {
        *target = serde_json::json!({});
    }
    target[key] = serde_json::json!(value);
    Ok(())
}
fn number(value: &str) -> DockerResult<serde_json::Value> {
    Ok(serde_json::json!(
        value.parse::<u64>().map_err(|_| error("invalid number"))?
    ))
}
/// Docker's size syntax in binary units: `512`, `1.5g`, `512mb`, `512MiB`.
/// Docker reads a limit of 0 as unlimited, so only a literal zero may produce it.
pub fn parse_bytes(value: &str) -> DockerResult<i64> {
    let invalid = || error(format!("invalid size {value:?}"));
    let lower = value.trim().to_ascii_lowercase();
    let split = lower
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(lower.len());
    let (number, unit) = lower.split_at(split);
    let shift = match unit.trim_start() {
        "" | "b" => 0,
        "k" | "kb" | "kib" => 10,
        "m" | "mb" | "mib" => 20,
        "g" | "gb" | "gib" => 30,
        "t" | "tb" | "tib" => 40,
        _ => return Err(invalid()),
    };
    let number: f64 = number.parse().map_err(|_| invalid())?;
    let bytes = number * (1_u64 << shift) as f64;
    if bytes >= i64::MAX as f64 || (number != 0.0 && bytes < 1.0) {
        return Err(invalid());
    }
    Ok(bytes as i64)
}

/// A Go duration as Docker accepts it, including compound forms such as `1m30s`.
pub fn parse_duration_ns(value: &str) -> DockerResult<u64> {
    let invalid = || error(format!("invalid duration {value:?}"));
    if value == "0" {
        return Ok(0);
    }
    let mut rest = value;
    let mut total = 0_u64;
    loop {
        let split = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .ok_or_else(invalid)?;
        let (number, tail) = rest.split_at(split);
        let end = tail
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(tail.len());
        let (unit, tail) = tail.split_at(end);
        let scale: u64 = match unit {
            "ns" => 1,
            "us" | "µs" => 1_000,
            "ms" => 1_000_000,
            "s" => NANOS_PER_SECOND,
            "m" => 60 * NANOS_PER_SECOND,
            "h" => 3_600 * NANOS_PER_SECOND,
            _ => return Err(invalid()),
        };
        let nanos = number.parse::<f64>().map_err(|_| invalid())? * scale as f64;
        if nanos >= u64::MAX as f64 {
            return Err(invalid());
        }
        total = total.checked_add(nanos as u64).ok_or_else(invalid)?;
        if tail.is_empty() {
            return Ok(total);
        }
        rest = tail;
    }
}
fn error(message: impl Into<String>) -> DockerError {
    DockerError::Docker(message.into())
}
