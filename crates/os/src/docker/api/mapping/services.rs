fn service_create(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let replicas = match args.value("--replicas") {
        Some(replicas) => number::<u64>(replicas)?,
        None => 1,
    };
    let body = serde_json::json!({
        "Name": args.value("--name").unwrap_or_default(),
        "TaskTemplate": {"ContainerSpec": {
            "Image": args.positional(0)?,
            "Env": args.values("--env").collect::<Vec<_>>(),
        }},
        "Mode": {"Replicated": {"Replicas": replicas}},
    });
    Ok(ApiRequest::new("POST", "/services/create")
        .body(body)
        .shape(ResponseShape::CreatedId))
}
