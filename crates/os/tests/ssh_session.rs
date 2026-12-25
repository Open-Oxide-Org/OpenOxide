//! The russh client against a real, unprivileged `sshd` on loopback. Skipped where there is none.
#![cfg(feature = "ssh")]

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use oxos::exec::{SshAuth, SshHostKey};
use oxos::ssh::{capture_host_key, connect_russh, execute_russh_cmd_stream};

const SSHD: &str = "/usr/sbin/sshd";
const TIMEOUT: Duration = Duration::from_secs(10);

struct Sshd(Child);

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn keygen(path: &Path, kind: &str) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-N", "", "-t", kind, "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[tokio::test]
async fn pinned_key_sessions_run_commands_with_ed25519_and_rsa_keys() {
    if !Path::new(SSHD).exists() {
        eprintln!("skipped: {SSHD} is not installed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| dir.path().join(name);
    keygen(&at("host"), "ed25519");
    keygen(&at("ed25519"), "ed25519");
    keygen(&at("rsa"), "rsa");
    let authorized = ["ed25519.pub", "rsa.pub"].map(|name| std::fs::read_to_string(at(name)).unwrap());
    std::fs::write(at("authorized"), authorized.concat()).unwrap();

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let _sshd = Sshd(
        Command::new(SSHD)
            .args(["-D", "-f", "/dev/null", "-p", &port.to_string()])
            .args(["-o", "ListenAddress=127.0.0.1", "-o", "UsePAM=no"])
            .args(["-o", "StrictModes=no", "-o", "PidFile=none"])
            .arg("-h")
            .arg(at("host"))
            .arg("-o")
            .arg(format!("AuthorizedKeysFile={}", at("authorized").display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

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
