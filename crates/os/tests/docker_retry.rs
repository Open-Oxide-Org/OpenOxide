//! Which failures `.retry()` waits on.

use oxos::docker::error::is_transient_docker_error;

#[test]
fn a_missing_object_is_not_retried() {
    for message in [
        "Error: no such service: web",
        "Error response from daemon: service web not found",
        "Error response from daemon: network openoxide-swarm not found",
        "Error: No such object: web",
    ] {
        assert!(!is_transient_docker_error(message), "{message}");
    }
}

#[test]
fn an_unreachable_daemon_is_still_retried() {
    for message in [
        "Cannot connect to the Docker daemon at unix:///var/run/docker.sock: connect: no such file or directory",
        "dial tcp 10.0.0.1:2375: connect: connection refused",
        "context deadline exceeded",
    ] {
        assert!(is_transient_docker_error(message), "{message}");
    }
}
