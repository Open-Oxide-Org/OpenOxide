//! Engine API answers reshaped into the rows `docker ... --format {{json .}}` prints.

use super::DockerApi;
use super::args::ApiArgs;
use crate::docker::{DockerError, DockerResult, decode};
use serde_json::{Value, json};

/// Which `ls` a row came from.
#[derive(Clone, Copy, Debug)]
pub enum RowKind {
    Container,
    Image,
    Volume,
    Network,
    Service,
    Node,
    Secret,
    Config,
}

impl RowKind {
    pub fn of(command: &str) -> Option<Self> {
        Some(match command {
            "container" => Self::Container,
            "image" | "images" => Self::Image,
            "volume" => Self::Volume,
            "network" => Self::Network,
            "service" => Self::Service,
            "node" => Self::Node,
            "secret" => Self::Secret,
            "config" => Self::Config,
            _ => return None,
        })
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn capitalised(value: &Value) -> String {
    let text = text(value);
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn labels(value: &Value) -> String {
    value
        .as_object()
        .map(|map| {
            map.iter()
                .map(|(key, value)| format!("{key}={}", text(value)))
                .collect::<Vec<_>>()
                .join(",")
        })
        .unwrap_or_default()
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn short_id(id: &Value, full: bool) -> String {
    let id = text(id);
    let id = id.strip_prefix("sha256:").unwrap_or(&id);
    if full {
        id.to_owned()
    } else {
        id.chars().take(12).collect()
    }
}

/// Docker's decimal sizes, three significant digits.
fn human_size(bytes: f64) -> String {
    let mut size = bytes;
    let mut unit = 0;
    let units = ["B", "kB", "MB", "GB", "TB"];
    while size >= 1000.0 && unit < units.len() - 1 {
        size /= 1000.0;
        unit += 1;
    }
    let decimals = if unit == 0 || size >= 100.0 {
        0
    } else if size >= 10.0 {
        1
    } else {
        2
    };
    format!("{size:.decimals$}{}", units[unit])
}

fn published(ports: &Value) -> String {
    items(ports)
        .map(|port| {
            let target = format!("{}/{}", text(&port["PrivatePort"]), text(&port["Type"]));
            match port["PublicPort"].as_u64() {
                Some(public) => format!("{}:{public}->{target}", text(&port["IP"])),
                None => target,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line per object, as the CLI prints them; `--quiet` prints the identifiers alone.
pub fn list(kind: RowKind, payload: &[u8], args: &ApiArgs) -> DockerResult<String> {
    let body: Value = decode(payload)?;
    let entries = match kind {
        RowKind::Volume => &body["Volumes"],
        _ => &body,
    };
    let entries = match entries {
        Value::Array(entries) => entries.as_slice(),
        Value::Null => &[],
        other => {
            return Err(DockerError::InvalidData(format!(
                "Docker API list did not answer with a list: {other}"
            )));
        }
    };
    let full = args.has("--no-trunc");
    let rows = entries.iter().flat_map(|entry| rows(kind, entry, full));
    let lines = rows.map(|row| {
        if !args.has("--quiet") {
            row.to_string()
        } else if matches!(kind, RowKind::Volume) {
            text(&row["Name"])
        } else {
            text(&row["ID"])
        }
    });
    Ok(lines.map(|line| line + "\n").collect())
}

fn rows(kind: RowKind, entry: &Value, full: bool) -> Vec<Value> {
    let spec = &entry["Spec"];
    let row = match kind {
        RowKind::Container => json!({
            "ID": short_id(&entry["Id"], full),
            "Image": entry["Image"],
            "Command": format!("\"{}\"", text(&entry["Command"])),
            "CreatedAt": text(&entry["Created"]),
            "RunningFor": "",
            "Ports": published(&entry["Ports"]),
            "Status": entry["Status"],
            "State": entry["State"],
            "Size": text(&entry["SizeRw"]),
            "Names": items(&entry["Names"])
                .map(|name| text(name).trim_start_matches('/').to_owned())
                .collect::<Vec<_>>()
                .join(","),
            "Labels": labels(&entry["Labels"]),
            "Mounts": items(&entry["Mounts"])
                .map(|mount| text(if mount["Name"].is_null() { &mount["Source"] } else { &mount["Name"] }))
                .collect::<Vec<_>>()
                .join(","),
            "Networks": entry["NetworkSettings"]["Networks"]
                .as_object()
                .map(|networks| networks.keys().cloned().collect::<Vec<_>>().join(","))
                .unwrap_or_default(),
        }),
        RowKind::Image => return image_rows(entry, full),
        RowKind::Volume => json!({
            "Name": entry["Name"],
            "Driver": entry["Driver"],
            "Scope": entry["Scope"],
            "Mountpoint": entry["Mountpoint"],
            "Labels": labels(&entry["Labels"]),
        }),
        RowKind::Network => json!({
            "ID": short_id(&entry["Id"], full),
            "Name": entry["Name"],
            "Driver": entry["Driver"],
            "Scope": entry["Scope"],
            "IPv6": text(&entry["EnableIPv6"]),
            "Internal": text(&entry["Internal"]),
            "Labels": labels(&entry["Labels"]),
            "CreatedAt": entry["Created"],
        }),
        RowKind::Service => service_row(entry, full),
        RowKind::Node => json!({
            "ID": entry["ID"],
            "Hostname": entry["Description"]["Hostname"],
            "Status": capitalised(&entry["Status"]["State"]),
            "Availability": capitalised(&spec["Availability"]),
            "ManagerStatus": if entry["ManagerStatus"]["Leader"].as_bool() == Some(true) {
                "Leader".to_owned()
            } else {
                capitalised(&entry["ManagerStatus"]["Reachability"])
            },
            "EngineVersion": entry["Description"]["Engine"]["EngineVersion"],
        }),
        RowKind::Secret | RowKind::Config => json!({
            "ID": entry["ID"],
            "Name": spec["Name"],
            "Driver": spec["Driver"]["Name"],
            "CreatedAt": entry["CreatedAt"],
            "UpdatedAt": entry["UpdatedAt"],
            "Labels": labels(&spec["Labels"]),
        }),
    };
    vec![row]
}

fn image_rows(entry: &Value, full: bool) -> Vec<Value> {
    let mut names = items(&entry["RepoTags"])
        .filter_map(Value::as_str)
        .filter_map(|reference| reference.rsplit_once(':'))
        .collect::<Vec<_>>();
    if names.is_empty() {
        names.push(("<none>", "<none>"));
    }
    let digest = items(&entry["RepoDigests"])
        .filter_map(Value::as_str)
        .find_map(|reference| reference.split_once('@'))
        .map_or("<none>", |(_, digest)| digest);
    names
        .into_iter()
        .map(|(repository, tag)| {
            json!({
                "ID": short_id(&entry["Id"], full),
                "Repository": repository,
                "Tag": tag,
                "Digest": digest,
                "CreatedAt": text(&entry["Created"]),
                "Size": human_size(entry["Size"].as_f64().unwrap_or_default()),
                "Containers": text(&entry["Containers"]),
            })
        })
        .collect()
}

fn image_name(image: &Value) -> String {
    let image = text(image);
    image
        .split_once('@')
        .map_or(image.as_str(), |(name, _)| name)
        .to_owned()
}

fn ports_of(endpoint: &Value) -> String {
    items(&endpoint["Ports"])
        .map(|port| {
            format!(
                "*:{}->{}/{}",
                text(&port["PublishedPort"]),
                text(&port["TargetPort"]),
                text(&port["Protocol"])
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn service_row(entry: &Value, full: bool) -> Value {
    let spec = &entry["Spec"];
    let mode = spec["Mode"]
        .as_object()
        .and_then(|mode| mode.keys().next())
        .map(|mode| match mode.as_str() {
            "ReplicatedJob" => "replicated job".to_owned(),
            "GlobalJob" => "global job".to_owned(),
            other => other.to_lowercase(),
        })
        .unwrap_or_default();
    let status = &entry["ServiceStatus"];
    let replicas = if status.is_object() {
        format!(
            "{}/{}",
            status["RunningTasks"].as_u64().unwrap_or_default(),
            status["DesiredTasks"].as_u64().unwrap_or_default()
        )
    } else {
        String::new()
    };
    json!({
        "ID": short_id(&entry["ID"], full),
        "Name": spec["Name"],
        "Mode": mode,
        "Replicas": replicas,
        "Image": image_name(&spec["TaskTemplate"]["ContainerSpec"]["Image"]),
        "Ports": ports_of(&entry["Endpoint"]),
    })
}

/// `service ps` / `node ps` rows; names need the services and hostnames the tasks refer to.
pub async fn tasks(api: &DockerApi, payload: &[u8], args: &ApiArgs) -> DockerResult<String> {
    let tasks: Vec<Value> = decode(payload)?;
    let services: Vec<Value> = api.get_json("/services").await?;
    let nodes: Vec<Value> = api.get_json("/nodes").await?;
    let lookup = |objects: &[Value], id: &Value| {
        objects
            .iter()
            .find(|object| object["ID"] == *id)
            .cloned()
            .unwrap_or_default()
    };
    Ok(tasks
        .iter()
        .map(|task| {
            let service = text(&lookup(&services, &task["ServiceID"])["Spec"]["Name"]);
            let slot = match task["Slot"].as_u64() {
                Some(slot) => slot.to_string(),
                None => text(&task["NodeID"]),
            };
            let state = &task["Status"];
            let row = json!({
                "ID": short_id(&task["ID"], args.has("--no-trunc")),
                "Name": format!("{service}.{slot}"),
                "Image": image_name(&task["Spec"]["ContainerSpec"]["Image"]),
                "Node": lookup(&nodes, &task["NodeID"])["Description"]["Hostname"],
                "DesiredState": capitalised(&task["DesiredState"]),
                "CurrentState": format!("{} {}", capitalised(&state["State"]), text(&state["Timestamp"])),
                "Error": state["Err"],
                "Ports": ports_of(&state["PortStatus"]),
            });
            if args.has("--quiet") {
                text(&row["ID"]) + "\n"
            } else {
                row.to_string() + "\n"
            }
        })
        .collect())
}

/// `docker port`: `80/tcp -> 0.0.0.0:8080`, one binding per line.
pub fn ports(payload: &[u8]) -> DockerResult<String> {
    let body: Value = decode(payload)?;
    let mut lines = String::new();
    for (port, bindings) in body["NetworkSettings"]["Ports"].as_object().into_iter().flatten() {
        for binding in items(bindings) {
            let host = text(&binding["HostIp"]);
            let host = if host.contains(':') { format!("[{host}]") } else { host };
            lines.push_str(&format!("{port} -> {host}:{}\n", text(&binding["HostPort"])));
        }
    }
    Ok(lines)
}

/// One `docker stats --no-stream` row from the Engine's raw counters.
pub fn stats(payload: &[u8]) -> DockerResult<String> {
    let body: Value = decode(payload)?;
    let number = |value: &Value| value.as_f64().unwrap_or_default();
    let cpu = &body["cpu_stats"];
    let previous = &body["precpu_stats"];
    let used = number(&cpu["cpu_usage"]["total_usage"]) - number(&previous["cpu_usage"]["total_usage"]);
    let system = number(&cpu["system_cpu_usage"]) - number(&previous["system_cpu_usage"]);
    let cpu_percent = if used > 0.0 && system > 0.0 {
        used / system * number(&cpu["online_cpus"]) * 100.0
    } else {
        0.0
    };
    let memory = &body["memory_stats"];
    let cache = number(&memory["stats"]["inactive_file"]).max(number(&memory["stats"]["total_inactive_file"]));
    let memory_used = (number(&memory["usage"]) - cache).max(0.0);
    let limit = number(&memory["limit"]);
    let memory_percent = if limit > 0.0 { memory_used / limit * 100.0 } else { 0.0 };
    let (received, sent) =
        body["networks"]
            .as_object()
            .into_iter()
            .flatten()
            .fold((0.0, 0.0), |(received, sent), (_, network)| {
                (
                    received + number(&network["rx_bytes"]),
                    sent + number(&network["tx_bytes"]),
                )
            });
    let block = |operation: &str| {
        items(&body["blkio_stats"]["io_service_bytes_recursive"])
            .filter(|entry| text(&entry["op"]).eq_ignore_ascii_case(operation))
            .map(|entry| number(&entry["value"]))
            .sum::<f64>()
    };
    let id = short_id(&body["id"], false);
    let row = json!({
        "BlockIO": format!("{} / {}", human_size(block("read")), human_size(block("write"))),
        "CPUPerc": format!("{cpu_percent:.2}%"),
        "Container": id,
        "ID": id,
        "MemPerc": format!("{memory_percent:.2}%"),
        "MemUsage": format!("{} / {}", binary_size(memory_used), binary_size(limit)),
        "Name": text(&body["name"]).trim_start_matches('/'),
        "NetIO": format!("{} / {}", human_size(received), human_size(sent)),
        "PIDs": text(&body["pids_stats"]["current"]),
    });
    Ok(row.to_string() + "\n")
}

fn binary_size(bytes: f64) -> String {
    let mut size = bytes;
    let mut unit = 0;
    let units = ["B", "KiB", "MiB", "GiB", "TiB"];
    while size >= 1024.0 && unit < units.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    format!("{size:.1}{}", units[unit])
}
