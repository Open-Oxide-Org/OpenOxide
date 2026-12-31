//! Paths are judged by where they lead, and the agent's own files are never written.

mod common;

use agent_proto::rpc::FileUploadHeader;
use host_runner::capabilities::exec::{self, ExecError, ExecRequest, Policy, protected_files};
use host_runner::hash::sha256_hex;
use host_runner::service::{HostConfig, HostService};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct Scene {
    _dir: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
    policy: Policy,
}

/// A root holding the agent's data, with links a repository could plant.
fn scene() -> Scene {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let (root, outside) = (base.join("root"), base.join("outside"));
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("authorized_keys"), "mine").unwrap();
    std::fs::write(root.join("data/identity.key"), "secret").unwrap();
    symlink(outside.join("authorized_keys"), root.join("file-link")).unwrap();
    symlink(&outside, root.join("dir-link")).unwrap();
    symlink(outside.join("absent"), root.join("dangling")).unwrap();
    symlink(root.join("data/identity.key"), root.join("key-link")).unwrap();
    let policy = Policy {
        tee_prefixes: vec![root.clone()],
        fs_roots: vec![root.clone()],
        protected: protected_files(&root.join("data")),
        ..Default::default()
    };
    Scene {
        _dir: dir,
        root,
        outside,
        policy,
    }
}

fn judge(policy: &Policy, program: &str, args: &[&str]) -> Result<(), ExecError> {
    let request = ExecRequest {
        program: program.into(),
        args: args.iter().map(ToString::to_string).collect(),
        stdin: None,
        timeout_ms: None,
        cwd: None,
        stream: false,
    };
    match exec::validate(policy, &request) {
        Ok(_) | Err(ExecError::Spawn(_)) => Ok(()),
        Err(error) => Err(error),
    }
}

fn path(root: &Path, name: &str) -> String {
    root.join(name).display().to_string()
}

#[test]
fn writes_do_not_follow_links_out_of_the_roots_or_into_the_agents_files() {
    let scene = scene();
    let at = |name: &str| path(&scene.root, name);
    for name in [
        "file-link",
        "dir-link/authorized_keys",
        "dir-link/new/deeper",
        "dangling",
        "key-link",
        "data/identity.key",
        "data/identity.pub",
        "data/update.confirmed",
    ] {
        let target = at(name);
        assert!(judge(&scene.policy, "tee", &[&target]).is_err(), "tee {name}");
    }
    let archive = at("a.tar");
    for folder in ["dir-link", "data"] {
        let target = at(folder);
        assert!(
            judge(&scene.policy, "tar", &["-xf", &archive, "-C", &target]).is_err(),
            "tar into {folder}"
        );
    }
    for name in ["dir-link/authorized_keys", "data", "data/identity.key", "dir-link/"] {
        let target = at(name);
        assert!(judge(&scene.policy, "rm", &["-rf", &target]).is_err(), "rm {name}");
    }
}

#[test]
fn removing_a_link_and_writing_ordinary_files_still_work() {
    let scene = scene();
    let at = |name: &str| path(&scene.root, name);
    for name in ["file-link", "dir-link", "dangling"] {
        let target = at(name);
        assert!(judge(&scene.policy, "rm", &["-f", &target]).is_ok(), "rm {name}");
    }
    for name in ["new/file", "data/other"] {
        let target = at(name);
        assert!(judge(&scene.policy, "tee", &[&target]).is_ok(), "tee {name}");
    }
}

#[tokio::test]
async fn an_upload_does_not_leave_its_roots_or_replace_the_agents_identity() {
    let scene = scene();
    let config = HostConfig {
        upload_roots: vec![scene.root.clone()],
        ..HostConfig::default()
    };
    let linked = common::link(Arc::new(HostService::new(scene.policy.clone(), config))).await;
    let upload = async |destination: String| {
        let header = FileUploadHeader {
            destination,
            total_size: 5,
            checksum_sha256: sha256_hex(b"owned"),
        };
        linked.client.upload_file(header, b"owned").await
    };

    for name in ["dir-link/authorized_keys", "dir-link/new/file", "data/identity.key"] {
        assert!(upload(path(&scene.root, name)).await.is_err(), "{name}");
    }
    assert_eq!(
        std::fs::read_to_string(scene.outside.join("authorized_keys")).unwrap(),
        "mine"
    );
    assert!(!scene.outside.join("new").exists());
    assert_eq!(
        std::fs::read_to_string(scene.root.join("data/identity.key")).unwrap(),
        "secret"
    );
    upload(path(&scene.root, "data/ordinary")).await.unwrap();
}
