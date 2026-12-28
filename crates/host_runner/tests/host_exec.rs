//! Every allow-listed program runs on the host itself; Docker is never used to stand in for one.
use host_runner::capabilities::exec::{self, ExecError, ExecRequest, Policy};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::Duration;

fn request(program: &str, args: &[&str]) -> ExecRequest {
    ExecRequest {
        program: program.into(),
        args: args.iter().map(ToString::to_string).collect(),
        stdin: None,
        timeout_ms: None,
        cwd: None,
        stream: false,
    }
}

/// A policy with an empty program directory and a Docker socket that records connections.
fn bare_host(root: &Path) -> (Policy, UnixListener) {
    let socket = root.join("docker.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::fs::create_dir(root.join("bin")).unwrap();
    let policy = Policy {
        unix_sockets: vec![socket],
        bin_dirs: vec![root.join("bin")],
        ..Default::default()
    };
    (policy, listener)
}

fn install(root: &Path, name: &str) {
    let path = root.join("bin").join(name);
    std::fs::write(&path, format!("#!/bin/sh\necho {name} \"$1\"\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_missing_tool_is_reported_without_asking_docker_and_runs_once_installed() {
    let dir = tempfile::tempdir().unwrap();
    let (policy, docker) = bare_host(dir.path());
    for (program, args) in [
        ("nixpacks", vec!["build", "."]),
        ("railpack", vec!["prepare", "."]),
        ("pack", vec!["build", "app"]),
        ("rclone", vec!["version"]),
        ("git", vec!["init"]),
    ] {
        let run = || exec::run(&policy, &request(program, &args), Duration::from_secs(5), 1024);

        let missing = run().unwrap_err();
        assert_eq!(missing.to_string(), format!("spawn: `{program}` not found"));
        assert!(matches!(missing, ExecError::Spawn(_)));

        install(dir.path(), program);
        let output = run().unwrap();
        assert_eq!(output.stdout, format!("{program} {}\n", args[0]).into_bytes());
    }
    assert!(docker.accept().is_err(), "Docker was contacted");
}

#[test]
fn the_allow_list_applies_to_installed_programs() {
    let dir = tempfile::tempdir().unwrap();
    let (policy, _docker) = bare_host(dir.path());
    for program in ["sh", "docker"] {
        install(dir.path(), program);
    }
    for request in [request("sh", &["-c", "id"]), request("docker", &["system", "prune"])] {
        let result = exec::run(&policy, &request, Duration::from_secs(5), 1024);
        assert!(matches!(result, Err(ExecError::Denied(_))), "{result:?}");
    }
}
