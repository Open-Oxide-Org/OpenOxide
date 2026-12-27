use super::mutations::{parse_bytes, parse_duration_ns};

fn container_create(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let mut config = serde_json::json!({"Env": [], "Labels": {}, "Cmd": [], "ExposedPorts": {}});
    let mut host = serde_json::json!({"Binds": [], "Mounts": [], "PortBindings": {}, "NetworkMode": "default", "CapAdd": [], "CapDrop": [], "Dns": [], "SecurityOpt": [], "Devices": []});
    let mut health = serde_json::Map::new();
    let mut env_files = Vec::new();
    let mut network = "default".to_string();
    let mut aliases = Vec::new();
    let mut query = Vec::new();
    for (flag, value) in args.flags() {
        match flag {
            "--name" => query.push(("name", value.to_owned())),
            "--platform" => query.push(("platform", value.to_owned())),
            "--hostname" => config["Hostname"] = serde_json::json!(value),
            "--workdir" => config["WorkingDir"] = serde_json::json!(value),
            "--user" => config["User"] = serde_json::json!(value),
            "--entrypoint" => config["Entrypoint"] = serde_json::json!(value.split_whitespace().collect::<Vec<_>>()),
            "--env" => push(&mut config["Env"], serde_json::json!(value)),
            "--env-file" => env_files.push(value.to_owned()),
            "--label" => {
                let (key, value) = value.split_once('=').unwrap_or((value, ""));
                config["Labels"][key] = serde_json::json!(value);
            }
            "--publish" => {
                let (key, binding) = port_binding(value);
                push(&mut host["PortBindings"][&key], binding);
                config["ExposedPorts"][key] = serde_json::json!({});
            }
            "--volume" => push(&mut host["Binds"], serde_json::json!(value)),
            "--mount" => push(
                &mut host["Mounts"],
                parse_mount(value).ok_or_else(|| DockerError::Docker(format!("unsupported mount {value:?}")))?,
            ),
            "--cap-add" => push(&mut host["CapAdd"], serde_json::json!(value)),
            "--cap-drop" => push(&mut host["CapDrop"], serde_json::json!(value)),
            "--dns" => push(&mut host["Dns"], serde_json::json!(value)),
            "--security-opt" => push(&mut host["SecurityOpt"], serde_json::json!(value)),
            "--device" => {
                let (src, dst, mode) = parse_device(value);
                push(
                    &mut host["Devices"],
                    serde_json::json!({"PathOnHost": src, "PathInContainer": dst, "CgroupPermissions": mode}),
                );
            }
            "--add-host" => {
                if !value.contains(':') {
                    return Err(DockerError::Docker(format!("invalid --add-host {value:?}")));
                }
                push(&mut host["ExtraHosts"], serde_json::json!(value));
            }
            "--sysctl" => {
                let (key, value) = key_value(value)?;
                host["Sysctls"][key] = serde_json::json!(value);
            }
            "--shm-size" => host["ShmSize"] = serde_json::json!(parse_bytes(value)?),
            "--restart" => host["RestartPolicy"] = restart_policy(value)?,
            "--memory" => host["Memory"] = serde_json::json!(parse_bytes(value)?),
            "--memory-reservation" => host["MemoryReservation"] = serde_json::json!(parse_bytes(value)?),
            "--cpus" => host["NanoCpus"] = serde_json::json!(nano_cpus(value)?),
            "--pid" => host["PidMode"] = serde_json::json!(value),
            "--stop-timeout" => config["StopTimeout"] = serde_json::json!(number::<u32>(value)?),
            "--log-driver" => host["LogConfig"]["Type"] = serde_json::json!(value),
            "--health-cmd" => {
                health.insert("Test".into(), serde_json::json!(["CMD-SHELL", value]));
            }
            "--health-interval" => {
                health.insert("Interval".into(), serde_json::json!(parse_duration_ns(value)?));
            }
            "--health-timeout" => {
                health.insert("Timeout".into(), serde_json::json!(parse_duration_ns(value)?));
            }
            "--health-retries" => {
                health.insert("Retries".into(), serde_json::json!(number::<u32>(value)?));
            }
            "--network-alias" => aliases.push(value.to_owned()),
            "--network" => {
                network = value.to_owned();
                host["NetworkMode"] = serde_json::json!(value);
            }
            "--init" => host["Init"] = serde_json::json!(true),
            "--rm" => host["AutoRemove"] = serde_json::json!(true),
            "--privileged" => host["Privileged"] = serde_json::json!(true),
            "--tty" => config["Tty"] = serde_json::json!(true),
            "--interactive" => config["OpenStdin"] = serde_json::json!(true),
            // Whether to wait is decided by the client, not part of the container.
            "--detach" => {}
            other => return Err(DockerError::Docker(format!("unmapped container flag {other}"))),
        }
    }
    config["Image"] = serde_json::json!(args.positional(0)?);
    config["Cmd"] = serde_json::json!(args.trailing());
    if !health.is_empty() {
        config["Healthcheck"] = serde_json::Value::Object(health);
    }
    config["HostConfig"] = host;
    if !aliases.is_empty() {
        config["NetworkingConfig"]["EndpointsConfig"][&network]["Aliases"] = serde_json::json!(aliases);
    }
    if !env_files.is_empty() {
        config["__openoxide_env_files"] = serde_json::json!(env_files);
    }
    Ok(ApiRequest::new("POST", query_path("/containers/create", query))
        .body(config)
        .shape(ResponseShape::CreatedId))
}

fn push(target: &mut serde_json::Value, value: serde_json::Value) {
    match target.as_array_mut() {
        Some(values) => values.push(value),
        None => *target = serde_json::json!([value]),
    }
}

fn port_binding(port: &str) -> (String, serde_json::Value) {
    let parts = port.split(':').collect::<Vec<_>>();
    let (host_ip, host_port, container_port) = match parts.as_slice() {
        [container] => ("", "", *container),
        [host, container] => ("", *host, *container),
        [ip, host, container] if ip.parse::<std::net::IpAddr>().is_ok() => (*ip, *host, *container),
        _ => ("", "", port),
    };
    let (container_port, protocol) = container_port.split_once('/').unwrap_or((container_port, "tcp"));
    let binding = if host_ip.is_empty() {
        serde_json::json!({"HostPort": host_port})
    } else {
        serde_json::json!({"HostIp": host_ip, "HostPort": host_port})
    };
    (format!("{container_port}/{protocol}"), binding)
}

fn parse_device(value: &str) -> (&str, &str, &str) {
    let mut parts = value.split(':');
    let src = parts.next().unwrap_or(value);
    let dst = parts.next().unwrap_or(src);
    let mode = parts.next().unwrap_or("rwm");
    (src, dst, mode)
}

fn parse_mount(value: &str) -> Option<serde_json::Value> {
    let mut mount = serde_json::json!({"Type": "volume", "ReadOnly": false});
    for part in value.split(',') {
        let (key, val) = part.split_once('=').unwrap_or((part, "true"));
        match key {
            "type" => mount["Type"] = serde_json::json!(val),
            "source" | "src" => mount["Source"] = serde_json::json!(val),
            "target" | "dst" | "destination" => mount["Target"] = serde_json::json!(val),
            "readonly" | "ro" => mount["ReadOnly"] = serde_json::json!(val != "false"),
            "consistency" => mount["Consistency"] = serde_json::json!(val),
            _ => return None,
        }
    }
    mount.get("Target")?;
    Some(mount)
}

fn restart_policy(value: &str) -> DockerResult<serde_json::Value> {
    let (name, max) = match value.split_once(':') {
        Some((name, max)) => (name, number::<u64>(max)?),
        None => (value, 0),
    };
    Ok(serde_json::json!({"Name": name, "MaximumRetryCount": max}))
}

fn container_update(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let mut body = serde_json::json!({});
    for (flag, value) in args.flags() {
        match flag {
            "--memory" => body["Memory"] = serde_json::json!(parse_bytes(value)?),
            "--cpus" => body["NanoCpus"] = serde_json::json!(nano_cpus(value)?),
            "--restart" => body["RestartPolicy"] = restart_policy(value)?,
            other => return Err(DockerError::Docker(format!("unmapped update flag {other}"))),
        }
    }
    let id = encode_path(args.positional(0)?);
    Ok(ApiRequest::new("POST", format!("/containers/{id}/update")).body(body))
}

fn container_stats(args: &ApiArgs) -> DockerResult<ApiRequest> {
    if args.positionals().len() > 1 && !args.has("--no-stream") {
        return Err(DockerError::Docker(
            "Docker Engine API mode streams the stats of one container only".into(),
        ));
    }
    let id = encode_path(args.positional(0)?);
    let stream = !args.has("--no-stream");
    Ok(ApiRequest::new(
        "GET",
        format!("/containers/{id}/stats?stream={stream}"),
    ))
}

/// `docker logs` and `docker service logs`; both streams must be asked for by name.
fn logs(args: &ApiArgs, kind: &str) -> DockerResult<ApiRequest> {
    let mut query = vec![("stdout", "true".to_string()), ("stderr", "true".to_string())];
    for (flag, value) in args.flags() {
        match flag {
            "--follow" => query.push(("follow", "true".into())),
            "--timestamps" => query.push(("timestamps", "true".into())),
            "--tail" => query.push(("tail", value.to_owned())),
            "--since" => query.push(("since", value.to_owned())),
            "--until" => query.push(("until", value.to_owned())),
            other => return Err(DockerError::Docker(format!("unmapped logs flag {other}"))),
        }
    }
    let id = encode_path(args.positional(0)?);
    Ok(ApiRequest::new("GET", query_path(&format!("/{kind}/{id}/logs"), query)))
}
