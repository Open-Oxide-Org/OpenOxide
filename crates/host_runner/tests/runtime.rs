//! The daemon's capped blocking pool: long commands must not queue everything else.
mod common;

use agent_grpc::v1::*;
use common::start_host_with;
use std::time::Duration;

#[test]
fn long_running_commands_leave_the_blocking_pool_free() {
    let bin = tempfile::tempdir().unwrap();
    let docker = bin.path().join("docker");
    std::fs::write(&docker, "#!/bin/sh\necho started\nexec sleep 20\n").unwrap();
    std::fs::set_permissions(&docker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    host_runner::runtime::build().unwrap().block_on(async {
        let mut host = start_host_with(false, |policy| policy.bin_dirs = vec![bin.path().to_path_buf()]).await;
        // More than the pool holds.
        let mut running = Vec::new();
        for _ in 0..12 {
            let mut output = host
                .client
                .exec_task(ExecTaskRequest {
                    command: "docker ps".into(),
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
            tokio::time::timeout(Duration::from_secs(5), output.message())
                .await
                .expect("a command was queued behind the others")
                .unwrap()
                .unwrap();
            running.push(output);
        }

        tokio::time::timeout(Duration::from_secs(3), tokio::task::spawn_blocking(|| ()))
            .await
            .expect("commands filled the blocking pool")
            .unwrap();
    });
}
