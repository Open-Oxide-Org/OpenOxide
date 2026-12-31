//! What a resolved compose project can reach beyond its own containers.

use serde_json::Value;

/// One line for each way a service of `config`, the JSON of `docker compose config`, gets at the
/// server. Folders inside `directory`, the project's own, are its to mount.
pub fn host_access(config: &Value, directory: &str) -> Vec<String> {
    let Some(services) = config["services"].as_object() else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    for (name, service) in services {
        let mut found = |what: String| findings.push(format!("service `{name}` {what}"));
        if service["privileged"].as_bool() == Some(true) {
            found("runs privileged".into());
        }
        for (key, namespace) in [("network_mode", "network"), ("pid", "process"), ("ipc", "IPC")] {
            if service[key].as_str() == Some("host") {
                found(format!("shares the server's {namespace} namespace"));
            }
        }
        for key in ["cap_add", "devices"] {
            if service[key].as_array().is_some_and(|added| !added.is_empty()) {
                found(format!("adds `{key}`"));
            }
        }
        for volume in service["volumes"].as_array().into_iter().flatten() {
            let Some(source) = volume["source"].as_str().filter(|_| volume["type"] == "bind") else {
                continue;
            };
            if source.ends_with("docker.sock") {
                found("mounts the Docker socket".into());
            } else if !within(source, directory) {
                found(format!("mounts `{source}` from the server"));
            }
        }
    }
    findings
}

fn within(source: &str, directory: &str) -> bool {
    !source.split('/').any(|part| part == "..")
        && source
            .strip_prefix(directory)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
