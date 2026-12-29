//! The panel's file calls, over a real link: what they read and change, and what they refuse.

mod common;

use agent_proto::Code;
use agent_proto::message::Capability;
use agent_proto::rpc::*;
use common::{start_host, start_host_with};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

fn whole(path: &str) -> HostFileRead {
    HostFileRead {
        path: path.into(),
        max_bytes: 1 << 20,
        ..Default::default()
    }
}

fn write(path: &str, content: &str) -> HostFileOp {
    HostFileOp::Write {
        path: path.into(),
        content: content.into(),
        mode: 0o644,
        backup: true,
        create_only: false,
    }
}

fn read_request(root: &str, files: Vec<HostFileRead>) -> ReadHostFilesRequest {
    ReadHostFilesRequest {
        root: root.into(),
        files,
    }
}

fn mode(path: &std::path::Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn several_files_are_read_at_once_by_range() {
    let host = start_host(false).await;
    let root = host.root.to_str().unwrap();
    fs::write(host.root.join("log"), "0123456789").unwrap();
    fs::write(host.root.join("binary"), [0, 255, b'\n']).unwrap();

    let range = HostFileRead {
        path: "log".into(),
        from_byte: 2,
        max_bytes: 3,
        from_end: false,
    };
    let tail = HostFileRead {
        from_end: true,
        ..range.clone()
    };
    let files = vec![range, whole("missing"), tail, whole("binary"), whole("")];
    let content = host.client.read_host_files(read_request(root, files)).await.unwrap();

    let entries: Vec<_> = content.entries().collect();
    assert_eq!(entries[0].1, b"234");
    assert!(entries[0].0.truncated);
    assert!(!entries[1].0.found);
    assert_eq!(entries[2].1, b"789");
    assert_eq!(entries[3].1, [0, 255, b'\n']);
    assert!(!entries[4].0.found, "a folder is not a file");
}

#[tokio::test]
async fn writes_are_atomic_keep_the_mode_and_back_up_the_old_version() {
    let host = start_host(false).await;
    let root = host.root.join("traefik");
    let request = |ops| ApplyHostFilesRequest {
        root: root.to_str().unwrap().into(),
        ops,
    };
    let ops = vec![
        HostFileOp::Mkdir { path: "dynamic".into() },
        write("dynamic/a.yml", "one"),
        HostFileOp::Touch {
            path: "acme.json".into(),
            mode: 0o600,
        },
    ];
    let first = host.client.apply_host_files(request(ops)).await.unwrap();
    assert_eq!(first.changes, [HostFileChange::Changed; 3]);
    let file = root.join("dynamic/a.yml");
    assert_eq!((mode(&file), mode(&root.join("acme.json"))), (0o644, 0o600));

    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let same = host
        .client
        .apply_host_files(request(vec![write("dynamic/a.yml", "one")]));
    assert_eq!(same.await.unwrap().changes, [HostFileChange::Unchanged]);
    let next = host
        .client
        .apply_host_files(request(vec![write("dynamic/a.yml", "two")]));
    assert_eq!(next.await.unwrap().changes, [HostFileChange::Changed]);
    assert_eq!(fs::read_to_string(&file).unwrap(), "two");
    assert_eq!(fs::read_to_string(root.join("dynamic/a.yml.bak")).unwrap(), "one");
    assert_eq!(mode(&file), 0o640);
    assert_eq!(
        fs::read_dir(root.join("dynamic")).unwrap().count(),
        2,
        "nothing left staged"
    );

    let create = HostFileOp::Write {
        path: "dynamic/a.yml".into(),
        content: "three".into(),
        mode: 0o644,
        backup: false,
        create_only: true,
    };
    let kept = host.client.apply_host_files(request(vec![create])).await.unwrap();
    assert_eq!(kept.changes, [HostFileChange::Exists]);

    let delete = || {
        vec![HostFileOp::Delete {
            path: "dynamic/a.yml".into(),
        }]
    };
    let gone = host.client.apply_host_files(request(delete())).await.unwrap();
    assert_eq!(gone.changes, [HostFileChange::Changed]);
    let again = host.client.apply_host_files(request(delete())).await.unwrap();
    assert_eq!(again.changes, [HostFileChange::Unchanged]);
}

#[tokio::test]
async fn nothing_outside_the_roots_is_reached() {
    let host = start_host(false).await;
    let root = host.root.to_str().unwrap();
    let outside = host.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "s3cret").unwrap();
    symlink(&outside, host.root.join("way-out")).unwrap();
    symlink(outside.join("secret"), host.root.join("link")).unwrap();
    symlink(outside.join("new"), host.root.join("dangling")).unwrap();

    for bad in [
        "/etc",
        "/",
        outside.to_str().unwrap(),
        &format!("{root}/way-out"),
        &format!("{root}/.."),
    ] {
        let refused = host
            .client
            .read_host_files(read_request(bad, vec![whole("secret")]))
            .await;
        assert_eq!(refused.unwrap_err().code(), Code::PermissionDenied, "{bad}");
    }

    let files = vec![
        whole("way-out/secret"),
        whole("link"),
        whole("../outside/secret"),
        whole(outside.join("secret").to_str().unwrap()),
    ];
    let content = host.client.read_host_files(read_request(root, files)).await.unwrap();
    assert!(content.data.is_empty() && content.files.iter().all(|file| !file.found));

    for path in ["way-out/x", "link", "dangling", "dangling/x", "../x", "way-out"] {
        let request = ApplyHostFilesRequest {
            root: root.into(),
            ops: vec![write(path, "x")],
        };
        assert!(host.client.apply_host_files(request).await.is_err(), "{path}");
    }
    assert_eq!(fs::read_to_string(outside.join("secret")).unwrap(), "s3cret");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

#[tokio::test]
async fn the_tree_stops_at_its_depth_and_skips_links() {
    let host = start_host(false).await;
    fs::create_dir_all(host.root.join("a/b/c")).unwrap();
    fs::write(host.root.join("a/file.yml"), "x: 1").unwrap();
    symlink("/etc", host.root.join("etc")).unwrap();

    let request = ListHostTreeRequest {
        root: host.root.to_str().unwrap().into(),
        max_depth: 2,
    };
    let tree = host.client.list_host_tree(request).await.unwrap();
    let mut paths: Vec<_> = tree.entries.iter().map(|entry| entry.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["a", "a/b", "a/file.yml"]);
}

#[tokio::test]
async fn only_a_host_with_shells_announces_scripts() {
    assert!(start_host(true).await.client.has(Capability::Script));
    assert!(!start_host_with(false, |_| {}).await.client.has(Capability::Script));
}
