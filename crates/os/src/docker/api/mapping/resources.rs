use crate::docker::core::types::ImageRef;

fn inspect(kind: &str, id: &str, suffix: &str) -> ApiRequest {
    ApiRequest::new("GET", format!("/{kind}/{id}{suffix}")).shape(ResponseShape::Array)
}

fn list(args: &ApiArgs, path: &str) -> DockerResult<ApiRequest> {
    if args.value("--format").is_some_and(|format| !is_json_format(format)) {
        return Err(DockerError::Docker(
            "Docker Engine API mode lists JSON rows only, not Go templates".into(),
        ));
    }
    let mut query = Vec::new();
    if args.has("--all") {
        query.push(("all", "true".to_string()));
    }
    // Running and desired task counts are only reported on request.
    if path == "/services" {
        query.push(("status", "true".to_string()));
    }
    let filters = filters(args.values("--filter"));
    if !filters.is_empty() {
        query.push(("filters", serde_json::Value::Object(filters).to_string()));
    }
    Ok(ApiRequest::new("GET", query_path(path, query)))
}

fn is_json_format(format: &str) -> bool {
    matches!(format, "json" | "{{json .}}")
}

fn tasks(args: &ApiArgs, kind: &str) -> DockerResult<ApiRequest> {
    let mut request = list(args, "/tasks")?;
    let mut filters = filters(args.values("--filter"));
    filters.insert(kind.to_owned(), serde_json::json!([args.positional(0)?]));
    request.path = query_path(
        "/tasks",
        vec![("filters", serde_json::Value::Object(filters).to_string())],
    );
    Ok(request)
}

fn system_events(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let mut query = Vec::new();
    for key in ["--since", "--until"] {
        if let Some(value) = args.value(key) {
            query.push((key.trim_start_matches('-'), value.to_owned()));
        }
    }
    let filters = filters(args.values("--filter"));
    if !filters.is_empty() {
        query.push(("filters", serde_json::Value::Object(filters).to_string()));
    }
    Ok(ApiRequest::new("GET", query_path("/events", query)))
}

fn prune(path: &str, args: &ApiArgs, all: Option<(&str, &str)>) -> DockerResult<ApiRequest> {
    let mut filters = filters(args.values("--filter"));
    if let Some((key, value)) = all
        && args.has("--all")
    {
        filters.insert(key.to_owned(), serde_json::json!([value]));
    }
    let query = if filters.is_empty() {
        Vec::new()
    } else {
        vec![("filters", serde_json::Value::Object(filters).to_string())]
    };
    Ok(ApiRequest::new("POST", query_path(path, query)))
}

fn registry_login(args: &ApiArgs) -> ApiRequest {
    let mut body = serde_json::json!({});
    if let Some(username) = args.value("--username") {
        body["username"] = serde_json::json!(username);
    }
    if let Some(password) = args.value("--password") {
        body["password"] = serde_json::json!(password);
    }
    if let Some(server) = args.positionals().first() {
        body["serveraddress"] = serde_json::json!(server);
    }
    ApiRequest::new("POST", "/auth").body(body)
}

fn labelled<'a>(pairs: impl Iterator<Item = &'a str>) -> DockerResult<serde_json::Value> {
    let mut object = serde_json::json!({});
    for pair in pairs {
        let (key, value) = key_value(pair)?;
        object[key] = serde_json::json!(value);
    }
    Ok(object)
}

fn volume_create(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let body = serde_json::json!({
        "Name": args.positional(0)?,
        "Driver": args.value("--driver").unwrap_or("local"),
        "Labels": labelled(args.values("--label"))?,
        "DriverOpts": labelled(args.values("--opt"))?,
    });
    Ok(ApiRequest::new("POST", "/volumes/create")
        .body(body)
        .shape(ResponseShape::CreatedId))
}

fn network_create(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let mut body = serde_json::json!({
        "Name": args.positional(0)?,
        "Driver": args.value("--driver").unwrap_or("bridge"),
        "Internal": args.has("--internal"),
        "Attachable": args.has("--attachable"),
        "Ingress": false,
        "EnableIPv6": args.has("--ipv6"),
        "Labels": labelled(args.values("--label"))?,
        "Options": labelled(args.values("--opt"))?,
        "IPAM": {"Driver": "default", "Config": ipam(args)?},
    });
    if let Some(scope) = args.value("--scope") {
        body["Scope"] = serde_json::json!(scope);
    }
    Ok(ApiRequest::new("POST", "/networks/create")
        .body(body)
        .shape(ResponseShape::CreatedId))
}

/// Pairs each gateway with the subnet that contains it, as the CLI does.
fn ipam(args: &ApiArgs) -> DockerResult<Vec<serde_json::Value>> {
    let mut configs = Vec::new();
    for subnet in args.values("--subnet") {
        let parsed: ipnet::IpNet = subnet
            .parse()
            .map_err(|_| DockerError::Docker(format!("invalid subnet {subnet:?}")))?;
        configs.push((parsed, serde_json::json!({"Subnet": subnet})));
    }
    for gateway in args.values("--gateway") {
        let address: std::net::IpAddr = gateway
            .parse()
            .map_err(|_| DockerError::Docker(format!("invalid gateway {gateway:?}")))?;
        let (_, config) = configs
            .iter_mut()
            .find(|(subnet, config)| subnet.contains(&address) && config.get("Gateway").is_none())
            .ok_or_else(|| DockerError::Docker(format!("no matching subnet for gateway {gateway}")))?;
        config["Gateway"] = serde_json::json!(gateway);
    }
    Ok(configs.into_iter().map(|(_, config)| config).collect())
}

fn image_reference(image: &str) -> DockerResult<ImageRef> {
    image
        .parse()
        .map_err(|error| DockerError::Docker(format!("invalid image reference {image:?}: {error}")))
}

/// The reference without its tag and digest.
fn repository(reference: &ImageRef) -> String {
    match &reference.registry {
        Some(registry) => format!("{registry}/{}", reference.repository),
        None => reference.repository.clone(),
    }
}

fn image_pull(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let reference = image_reference(args.positional(0)?)?;
    let mut query = vec![("fromImage", repository(&reference))];
    // Without a tag the Engine pulls every tag of the repository.
    if !args.has("--all-tags") {
        let tag = reference.digest.or(reference.tag).unwrap_or_else(|| "latest".into());
        query.push(("tag", tag));
    }
    if let Some(platform) = args.value("--platform") {
        query.push(("platform", platform.to_owned()));
    }
    Ok(ApiRequest::new("POST", query_path("/images/create", query)))
}

fn image_push(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let reference = image_reference(args.positional(0)?)?;
    let path = format!("/images/{}/push", encode_path(&repository(&reference)));
    let tag = reference.tag.unwrap_or_else(|| "latest".into());
    Ok(ApiRequest::new("POST", query_path(&path, vec![("tag", tag)])))
}

fn image_tag(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let source = encode_path(args.positional(0)?);
    let target = image_reference(args.positional(1)?)?;
    let query = vec![
        ("repo", repository(&target)),
        ("tag", target.tag.unwrap_or_else(|| "latest".into())),
    ];
    Ok(ApiRequest::new(
        "POST",
        query_path(&format!("/images/{source}/tag"), query),
    ))
}

fn network_membership(args: &ApiArgs, action: &str) -> DockerResult<ApiRequest> {
    let network = encode_path(args.positional(0)?);
    let container = args.positional(1)?;
    let body = if action == "disconnect" {
        serde_json::json!({"Container": container, "Force": false})
    } else {
        serde_json::json!({"Container": container, "EndpointConfig": {}})
    };
    Ok(ApiRequest::new("POST", format!("/networks/{network}/{action}")).body(body))
}
