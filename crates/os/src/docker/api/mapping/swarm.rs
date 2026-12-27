fn swarm_init(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let mut body = serde_json::json!({
        "ListenAddr": args.value("--listen-addr").unwrap_or("0.0.0.0:2377"),
        "ForceNewCluster": args.has("--force-new-cluster"),
    });
    if let Some(address) = args.value("--advertise-addr") {
        body["AdvertiseAddr"] = serde_json::json!(address);
    }
    if let Some(port) = args.value("--data-path-port") {
        body["DataPathPort"] = serde_json::json!(number::<u16>(port)?);
    }
    let pools = args.values("--default-addr-pool").collect::<Vec<_>>();
    if !pools.is_empty() {
        body["DefaultAddrPool"] = serde_json::json!(pools);
    }
    if let Some(length) = args.value("--default-addr-pool-mask-length") {
        body["SubnetSize"] = serde_json::json!(number::<u8>(length)?);
    }
    Ok(ApiRequest::new("POST", "/swarm/init").body(body))
}

fn swarm_join(args: &ApiArgs) -> DockerResult<ApiRequest> {
    let mut body = serde_json::json!({
        "ListenAddr": args.value("--listen-addr").unwrap_or("0.0.0.0:2377"),
        "RemoteAddrs": [args.positional(0)?],
    });
    if let Some(token) = args.value("--token") {
        body["JoinToken"] = serde_json::json!(token);
    }
    if let Some(address) = args.value("--advertise-addr") {
        body["AdvertiseAddr"] = serde_json::json!(address);
    }
    if let Some(port) = args.value("--data-path-port") {
        body["DataPathPort"] = serde_json::json!(number::<u16>(port)?);
    }
    Ok(ApiRequest::new("POST", "/swarm/join").body(body))
}
