//! What the CLI path does with `.retry()`, `.cancel_with()`, stdin and scripts.

use oxos::docker::DockerCli;
use oxos::exec::script::{IntoCommand, ScriptPipeline};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// A `docker` that logs each call with its stdin, then runs `then`.
fn fake_docker(then: &str) -> (tempfile::TempDir, DockerCli) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("docker");
    let log = directory.path().join("log");
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{log}'\ncase \"$*\" in *'--compose-file -'*|*' -i '*) cat >> '{log}' ;; esac\n{then}\n",
        log = log.display()
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cli = DockerCli::with_executable(path);
    (directory, cli)
}

fn log(directory: &tempfile::TempDir) -> String {
    std::fs::read_to_string(directory.path().join("log")).unwrap_or_default()
}

const UNREACHABLE: &str = "echo 'connection refused' >&2; exit 1";

#[tokio::test]
async fn pull_and_build_retry() {
    let (directory, cli) = fake_docker(UNREACHABLE);
    assert!(cli.images().pull("app").retry(1).pull().await.is_err());
    assert!(cli.images().build(".").retry(1).build().await.is_err());
    let log = log(&directory);
    assert_eq!(log.matches("image pull app").count(), 2, "{log}");
    assert_eq!(log.matches("image build .").count(), 2, "{log}");
}

#[tokio::test]
async fn pull_build_and_create_honour_a_cancelled_token() {
    let (directory, cli) = fake_docker("exit 0");
    let token = CancellationToken::new();
    token.cancel();
    assert!(
        cli.images()
            .pull("app")
            .cancel_with(token.clone())
            .pull()
            .await
            .is_err()
    );
    assert!(
        cli.images()
            .build(".")
            .cancel_with(token.clone())
            .build()
            .await
            .is_err()
    );
    assert!(
        cli.networks()
            .create("n")
            .cancel_with(token.clone())
            .run()
            .await
            .is_err()
    );
    assert!(
        cli.volumes()
            .create("v")
            .cancel_with(token.clone())
            .run()
            .await
            .is_err()
    );
    let containers = cli.containers();
    let exec = containers.exec("web").interactive().cancel_with(token);
    assert!(exec.run_with_stdin(["cat"], "x").await.is_err());
    assert_eq!(log(&directory), "");
}

#[tokio::test]
async fn cancelling_ends_the_wait_between_retries() {
    let (_directory, cli) = fake_docker(UNREACHABLE);
    let token = CancellationToken::new();
    let canceller = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        canceller.cancel();
    });
    let started = Instant::now();
    let error = cli
        .images()
        .pull("app")
        .retry(3)
        .cancel_with(token)
        .pull()
        .await
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    assert!(matches!(error, oxos::docker::DockerError::StreamCancelled), "{error}");
}

#[tokio::test]
async fn stack_deploy_pipes_the_compose_content() {
    let (directory, cli) = fake_docker("exit 0");
    cli.stacks()
        .deploy("web")
        .compose_string("services: {}\n")
        .run()
        .await
        .unwrap();
    cli.stacks()
        .deploy("env")
        .compose_bytes(b"version: '3'\n")
        .env("TAG", "v1")
        .run()
        .await
        .unwrap();
    let log = log(&directory);
    assert!(log.contains("services: {}"), "{log}");
    assert!(log.contains("version: '3'"), "{log}");
}

#[test]
fn ssh_forwarding_uses_the_ssh_flag() {
    let cli = DockerCli::new_local();
    let command = cli.images().build(".").ssh("default").print();
    assert_eq!(command, "docker image build --ssh default .");
}

#[test]
fn script_arguments_cannot_break_out_of_their_word() {
    let cli = DockerCli::new_local();
    let images = cli.images();
    let build = images.build("my app").build_arg("A", "1; touch /tmp/pwned $(id)");
    assert_eq!(
        build.build_str(),
        "docker image build --build-arg 'A=1; touch /tmp/pwned $(id)' 'my app'"
    );
    let script = ScriptPipeline::new()
        .cmd(cli.images().pull("nginx; rm -rf /"))
        .compile();
    assert!(script.contains("docker image pull 'nginx; rm -rf /'"), "{script}");
}

#[test]
fn a_script_variable_still_expands() {
    let cli = DockerCli::new_local();
    assert_eq!(
        cli.containers().start("$name").build_str(),
        "docker container start \"$name\""
    );
}
