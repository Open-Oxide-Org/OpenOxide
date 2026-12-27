//! The pinned scripts through the SSH fallback: quoting and binary stdin against a real `sshd`.
#![cfg(feature = "ssh")]

use std::time::Duration;

use oxos::OsCli;
use oxos::exec::{CommandExecutor, RemoteExecutor, SshAuth, SshHostKey};
use oxos::ssh::capture_host_key;
use sha2::{Digest, Sha256};

#[path = "common/sshd.rs"]
mod sshd;

#[tokio::test]
async fn awkward_names_and_binary_content_survive_ssh() {
    if !sshd::installed() {
        return;
    }
    let keys = tempfile::tempdir().unwrap();
    let (_sshd, port) = sshd::start(keys.path(), &["ed25519"], &[]).await;
    let host_key = capture_host_key("127.0.0.1", port, Duration::from_secs(10))
        .await
        .unwrap();
    let executor = CommandExecutor::Remote(Box::new(RemoteExecutor::new(
        "127.0.0.1",
        port,
        std::env::var("USER").unwrap(),
        SshAuth::KeyFile(keys.path().join("ed25519")),
        SshHostKey::PinnedSha256(host_key.fingerprint),
    )));
    let files = tempfile::tempdir().unwrap();
    let root = files.path().canonicalize().unwrap();
    let pinned = OsCli::new(&executor).dir(root.to_str().unwrap()).pinned();
    let name = "$(touch pwned) 'q' $HOME";
    let content = b"\0\xff\r\nend\n";

    pinned.create_file(name).await.unwrap();
    let empty: String = Sha256::digest([]).iter().map(|byte| format!("{byte:02x}")).collect();
    pinned.replace(name, &empty, content).await.unwrap();

    assert_eq!(pinned.read(name, 1024).await.unwrap().bytes, content);
    assert_eq!(pinned.list(10).await.unwrap().entries[0].name, name);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}
