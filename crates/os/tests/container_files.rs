//! The pinned operations inside real containers: BusyBox (`alpine`) and GNU with dash
//! (`debian`). Skipped where Docker or the image is not at hand.

use std::process::Command;

use oxos::OsCli;
use oxos::dir::{EntryKind, PinnedDir, PinnedError, PinnedFailure};
use oxos::exec::{CommandExecutor, LocalExecutor};
use sha2::{Digest, Sha256};

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = docker(&["rm", "-f", &self.0]);
    }
}

fn docker(args: &[&str]) -> Option<String> {
    let output = Command::new("docker").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn start(image: &str, options: &[&str]) -> Option<Container> {
    docker(&["image", "inspect", image])?;
    let mut args = vec!["run", "-d"];
    args.extend_from_slice(options);
    args.extend_from_slice(&[image, "sleep", "300"]);
    let id = docker(&args).expect("the container starts");
    Some(Container(id))
}

fn inside(container: &Container, script: &str) -> String {
    docker(&["exec", &container.0, "sh", "-c", script]).expect("setup runs")
}

fn pinned<'a>(executor: &'a CommandExecutor, container: &Container, directory: &str) -> PinnedDir<'a> {
    OsCli::new(executor).dir(directory).pinned().in_container(&container.0)
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn refused<T: std::fmt::Debug>(result: Result<T, PinnedError>) -> PinnedFailure {
    match result {
        Err(PinnedError::Refused(failure)) => failure,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

const AWKWARD: [&str; 6] = ["with space", "quo'te\"d", "$(id)", "-rf", "new\nline", "$HOME"];

async fn every_operation(image: &str) {
    let Some(container) = start(image, &["--tmpfs", "/work/held/mount"]) else {
        eprintln!("skipped: no Docker or no {image}");
        return;
    };
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let work = pinned(&executor, &container, "/work");
    work.probe().await.unwrap();

    for name in AWKWARD {
        work.create_file(name).await.unwrap();
    }
    work.create_file(".hidden").await.unwrap();
    work.create_dir("sub").await.unwrap();
    inside(
        &container,
        "cd /work && ln -s sub to-sub && ln -s nowhere broken && chown 1000:1000 sub",
    );

    let listing = work.list(100).await.unwrap();
    assert!(!listing.truncated);
    assert_eq!(listing.entries.len(), AWKWARD.len() + 5);
    let find = |name: &str| listing.entries.iter().find(|entry| entry.name == name).unwrap();
    for name in AWKWARD {
        assert_eq!(find(name).kind, EntryKind::File);
    }
    assert_eq!(find(".hidden").owner, "root");
    assert_eq!(find("sub").kind, EntryKind::Directory);
    assert_eq!(find("to-sub").target_kind, Some(EntryKind::Directory));
    assert_eq!(find("to-sub").link_target.as_deref(), Some("sub"));
    assert_eq!(find("broken").target_kind, None);
    let capped = work.list(2).await.unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.entries.len(), 2);
    assert_eq!(
        pinned(&executor, &container, "/work/held/mount")
            .list(10)
            .await
            .unwrap()
            .entries,
        []
    );

    let resolved = work.resolve("to-sub").await.unwrap();
    assert_eq!(
        (resolved.kind, resolved.path.as_str()),
        (EntryKind::Directory, "/work/sub")
    );
    assert_eq!(refused(work.resolve("broken").await), PinnedFailure::Missing);
    assert_eq!(
        refused(pinned(&executor, &container, "/work/to-sub").list(10).await),
        PinnedFailure::NotCanonical
    );

    // Binary bytes survive both directions, and a save keeps the owner and mode.
    let binary = b"line\r\n\0binary\xff\n";
    inside(&container, "cd /work && : > f && chown 1000:1000 f && chmod 640 f");
    work.replace("f", &sha(b""), binary).await.unwrap();
    let read = work.read("f", 1024).await.unwrap();
    assert_eq!(read.bytes, binary);
    assert_eq!(read.mode, 0o640);
    assert_eq!(inside(&container, "stat -c '%u:%g %a' /work/f"), "1000:1000 640");
    assert_eq!(
        refused(work.replace("f", &sha(b"old"), b"x").await),
        PinnedFailure::Changed
    );
    assert_eq!(refused(work.read_whole("f", 4).await), PinnedFailure::TooLarge);
    assert_eq!(refused(work.read("to-sub", 4).await), PinnedFailure::NotAFile);

    let sub = pinned(&executor, &container, "/work/sub");
    sub.create_file("owned").await.unwrap();
    assert_eq!(inside(&container, "stat -c '%u:%g' /work/sub/owned"), "1000:1000");

    assert_eq!(refused(work.create_file("f").await), PinnedFailure::Exists);
    assert_eq!(refused(work.create_dir("sub").await), PinnedFailure::Exists);
    assert_eq!(refused(work.rename("f", "sub").await), PinnedFailure::Exists);
    assert_eq!(refused(work.rename("gone", "there").await), PinnedFailure::Missing);
    work.rename("f", "renamed").await.unwrap();

    let staged = work.stage("upload").await.unwrap();
    work.append(&staged, b"ab\0").await.unwrap();
    work.append(&staged, b"cd").await.unwrap();
    assert_eq!(
        refused(work.commit(&staged, "upload", 9, &sha(b"ab\0cd")).await),
        PinnedFailure::Incomplete
    );
    work.commit(&staged, "upload", 5, &sha(b"ab\0cd")).await.unwrap();
    assert_eq!(work.read("upload", 64).await.unwrap().bytes, b"ab\0cd");
    let staged = work.stage("other").await.unwrap();
    work.discard(&staged).await.unwrap();

    // Neither a mount nor a folder holding one is removed or renamed.
    assert_eq!(refused(work.remove("held").await), PinnedFailure::Mounted);
    assert_eq!(refused(work.rename("held", "moved").await), PinnedFailure::Mounted);
    let etc = pinned(&executor, &container, "/etc");
    assert_eq!(refused(etc.remove("hosts").await), PinnedFailure::Mounted);

    work.remove("sub").await.unwrap();
    work.remove("to-sub").await.unwrap();
    for name in AWKWARD {
        work.remove(name).await.unwrap();
    }
    assert_eq!(refused(work.remove("sub").await), PinnedFailure::Missing);
}

#[tokio::test]
async fn busybox_containers() {
    every_operation("alpine:latest").await;
}

#[tokio::test]
async fn gnu_containers_with_dash() {
    every_operation("debian:13-slim").await;
}

#[tokio::test]
async fn a_read_only_container_says_so() {
    let Some(container) = start("alpine:latest", &["--read-only"]) else {
        return;
    };
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let etc = pinned(&executor, &container, "/etc");
    assert_eq!(refused(etc.create_file("new").await), PinnedFailure::ReadOnly);
    assert_eq!(refused(etc.create_dir("new").await), PinnedFailure::ReadOnly);
    assert_eq!(refused(etc.remove("motd").await), PinnedFailure::ReadOnly);
    assert_eq!(refused(etc.rename("motd", "new").await), PinnedFailure::ReadOnly);
    assert_eq!(refused(etc.stage("new").await), PinnedFailure::ReadOnly);
    let motd = etc.read("motd", 4096).await.unwrap().bytes;
    assert_eq!(
        refused(etc.replace("motd", &sha(&motd), b"x").await),
        PinnedFailure::ReadOnly
    );
}
