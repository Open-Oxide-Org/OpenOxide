/// The single request a command maps to, or `None` when it has none or carries something the
/// Engine API mode does not understand. [`request_for`] says which.
pub fn map_cli_args(args: &[String]) -> Option<ApiRequest> {
    request_for(args).ok()
}

pub(crate) fn request_for(args: &[String]) -> DockerResult<ApiRequest> {
    let parsed = ApiArgs::parse(args)?;
    let command = args.first().map(String::as_str).unwrap_or_default();
    let action = args.get(1).map(String::as_str).unwrap_or_default();
    let unmapped = || DockerError::Docker(format!("no Docker Engine API mapping for: docker {}", args.join(" ")));
    let id = || parsed.positional(0).map(encode_path);
    let force = parsed.has("--force");

    Ok(match (command, action) {
        ("container", "ls" | "ps") => list(&parsed, "/containers/json")?,
        ("image", "ls") | ("images", _) => list(&parsed, "/images/json")?,
        ("volume", "ls") => list(&parsed, "/volumes")?,
        ("network", "ls") => list(&parsed, "/networks")?,
        ("secret", "ls") => list(&parsed, "/secrets")?,
        ("config", "ls") => list(&parsed, "/configs")?,
        ("service", "ls") => list(&parsed, "/services")?,
        ("node", "ls") => list(&parsed, "/nodes")?,
        ("service", "ps") => tasks(&parsed, "service")?,
        ("node", "ps") => tasks(&parsed, "node")?,
        ("volume", "create") => volume_create(&parsed)?,
        ("network", "create") => network_create(&parsed)?,
        ("image", "pull") => image_pull(&parsed)?,
        ("image", "push") => image_push(&parsed)?,
        ("image", "tag") => image_tag(&parsed)?,
        ("image", "rm" | "remove") => ApiRequest::new("DELETE", format!("/images/{}?force={force}", id()?)),
        ("image", "history") => ApiRequest::new("GET", format!("/images/{}/history", id()?)),
        ("image", "inspect") => inspect("images", &id()?, "/json"),
        ("container", "inspect") => inspect("containers", &id()?, "/json"),
        ("volume", "inspect") => inspect("volumes", &id()?, ""),
        ("network", "inspect") => inspect("networks", &id()?, ""),
        ("secret", "inspect") => inspect("secrets", &id()?, ""),
        ("config", "inspect") => inspect("configs", &id()?, ""),
        ("service", "inspect") => inspect("services", &id()?, ""),
        ("node", "inspect") => inspect("nodes", &id()?, ""),
        ("volume", "rm" | "remove") => ApiRequest::new("DELETE", format!("/volumes/{}", id()?)),
        ("network", "rm" | "remove") => ApiRequest::new("DELETE", format!("/networks/{}", id()?)),
        ("secret", "rm" | "remove") => ApiRequest::new("DELETE", format!("/secrets/{}", id()?)),
        ("config", "rm" | "remove") => ApiRequest::new("DELETE", format!("/configs/{}", id()?)),
        ("service", "rm" | "remove") => ApiRequest::new("DELETE", format!("/services/{}", id()?)),
        ("node", "rm" | "remove") => ApiRequest::new("DELETE", format!("/nodes/{}?force={force}", id()?)),
        ("service", "create") => service_create(&parsed)?,
        ("service", "logs") => logs(&parsed, "services")?,
        ("container", "logs") => logs(&parsed, "containers")?,
        ("swarm", "init") => swarm_init(&parsed)?,
        ("swarm", "join") => swarm_join(&parsed)?,
        ("swarm", "leave") => ApiRequest::new("POST", format!("/swarm/leave?force={force}")),
        ("swarm", "unlock") => {
            ApiRequest::new("POST", "/swarm/unlock").body(serde_json::json!({"UnlockKey": parsed.positional(0)?}))
        }
        ("swarm", "inspect") => ApiRequest::new("GET", "/swarm"),
        ("system", "info") | ("info", _) => ApiRequest::new("GET", "/info"),
        ("version", _) => ApiRequest::new("GET", "/version"),
        ("system", "df") => ApiRequest::new("GET", "/system/df"),
        ("system", "events") => system_events(&parsed)?,
        ("login", _) | ("system", "login") => registry_login(&parsed),
        ("container", "start" | "stop" | "restart" | "kill" | "pause" | "unpause" | "wait") => {
            ApiRequest::new("POST", format!("/containers/{}/{action}", id()?))
        }
        ("container", "top") => ApiRequest::new("GET", format!("/containers/{}/top", id()?)),
        // The Engine has no port endpoint; the bindings are part of inspect.
        ("container", "port") => ApiRequest::new("GET", format!("/containers/{}/json", id()?)),
        ("container", "stats") => container_stats(&parsed)?,
        ("container", "rename") => ApiRequest::new(
            "POST",
            format!(
                "/containers/{}/rename?name={}",
                id()?,
                encode_query(parsed.positional(1)?)
            ),
        ),
        ("container", "update") => container_update(&parsed)?,
        ("container", "rm" | "remove") => ApiRequest::new(
            "DELETE",
            format!(
                "/containers/{}?force={force}&v={}&link={}",
                id()?,
                parsed.has("--volumes"),
                parsed.has("--link")
            ),
        ),
        ("container", "create") => container_create(&parsed)?,
        ("container", "run") => {
            let mut request = container_create(&parsed)?;
            request.start_created = true;
            request
        }
        ("network", "connect" | "disconnect") => network_membership(&parsed, action)?,
        ("container", "prune") => prune("/containers/prune", &parsed, None)?,
        ("network", "prune") => prune("/networks/prune", &parsed, None)?,
        ("image", "prune") => prune("/images/prune", &parsed, Some(("dangling", "false")))?,
        ("volume", "prune") => prune("/volumes/prune", &parsed, Some(("all", "true")))?,
        _ => return Err(unmapped()),
    })
}
