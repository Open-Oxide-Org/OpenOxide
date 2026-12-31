//! The warning a deployment gives for a compose project that reaches the server.

use host_tasks::host_access;
use serde_json::json;

#[test]
fn ways_onto_the_server_are_named() {
    let config = json!({ "services": { "agent": {
        "privileged": true,
        "network_mode": "host",
        "pid": "host",
        "cap_add": ["SYS_ADMIN"],
        "volumes": [
            { "type": "bind", "source": "/var/run/docker.sock", "target": "/var/run/docker.sock" },
            { "type": "bind", "source": "/", "target": "/host" },
            { "type": "bind", "source": "/opt/openoxide/compose/7/../8", "target": "/other" },
        ],
    } } });

    let findings = host_access(&config, "/opt/openoxide/compose/7");

    assert_eq!(findings.len(), 7, "{findings:#?}");
    assert!(
        findings.iter().any(|line| line.contains("Docker socket")),
        "{findings:#?}"
    );
}

#[test]
fn an_ordinary_project_is_not_warned_about() {
    let config = json!({ "services": { "web": {
        "image": "nginx",
        "volumes": [
            { "type": "volume", "source": "data", "target": "/data" },
            { "type": "bind", "source": "/opt/openoxide/compose/7/conf", "target": "/etc/nginx" },
        ],
    } } });

    assert!(host_access(&config, "/opt/openoxide/compose/7").is_empty());
}
