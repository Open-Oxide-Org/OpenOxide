//! The russh client against a real, unprivileged `sshd` on loopback. Skipped where there is none.
#![cfg(feature = "ssh")]

use std::time::Duration;

use oxos::exec::{SshAuth, SshHostKey};
use oxos::ssh::{capture_host_key, connect_russh, execute_russh_cmd_stream};

#[path = "common/sshd.rs"]
mod sshd;

const TIMEOUT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn pinned_key_sessions_run_commands_with_ed25519_and_rsa_keys() {
    if !sshd::installed() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    let (_sshd, port) = sshd::start(dir.path(), &["ed25519", "rsa"], &[]).await;

    let host_key = capture_host_key("127.0.0.1", port, TIMEOUT).await.unwrap();
    let public = std::fs::read_to_string(at("host.pub")).unwrap();
    assert!(public.starts_with(&host_key.openssh_key));
    let pinned = SshHostKey::PinnedSha256(host_key.fingerprint);
    let user = std::env::var("USER").unwrap();

    for key in ["ed25519", "rsa"] {
        let auth = SshAuth::KeyFile(at(key));
        let session = connect_russh("127.0.0.1", port, &user, &auth, &pinned, TIMEOUT)
            .await
            .unwrap();
        let (code, stdout, stderr) = execute_russh_cmd_stream(&session, "cat; echo oops >&2; exit 3", b"input", None)
            .await
            .unwrap();
        assert_eq!((code, stdout), (3, b"input".to_vec()));
        // The login shell may add its own startup warnings ahead of ours.
        assert!(stderr.ends_with(b"oops\n"));
    }

    let wrong = SshHostKey::PinnedSha256("AAAA".into());
    let auth = SshAuth::KeyFile(at("ed25519"));
    assert!(
        connect_russh("127.0.0.1", port, &user, &auth, &wrong, TIMEOUT)
            .await
            .is_err()
    );
}
