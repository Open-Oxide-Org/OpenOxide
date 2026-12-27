//! The port probe from this host and from a real `sshd` on loopback.

use std::net::TcpListener;

use oxos::exec::{CommandExecutor, LocalExecutor};
use oxos::network::{PortProbe, probe_port};

#[cfg(feature = "ssh")]
#[path = "common/sshd.rs"]
mod sshd;

fn listener() -> (TcpListener, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

fn unused_port() -> u16 {
    listener().1
}

#[tokio::test]
async fn a_local_probe_dials_the_port_itself() {
    let executor = CommandExecutor::Local(LocalExecutor::default());
    let (_listening, open) = listener();
    assert_eq!(probe_port(&executor, "127.0.0.1", open).await, PortProbe::Open);
    assert_eq!(
        probe_port(&executor, "127.0.0.1", unused_port()).await,
        PortProbe::Closed
    );
}

#[cfg(feature = "ssh")]
mod over_ssh {
    use oxos::exec::{CommandExecutor, RemoteExecutor, SshAuth, SshHostKey};
    use oxos::network::{PortProbe, probe_port};

    use super::{listener, sshd, unused_port};

    fn executor(dir: &std::path::Path, port: u16) -> CommandExecutor {
        CommandExecutor::Remote(Box::new(RemoteExecutor::new(
            "127.0.0.1",
            port,
            std::env::var("USER").unwrap(),
            SshAuth::KeyFile(dir.join("ed25519")),
            SshHostKey::InsecureAcceptAny,
        )))
    }

    #[tokio::test]
    async fn sshd_dials_the_port() {
        if !sshd::installed() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (_sshd, port) = sshd::start(dir.path(), &["ed25519"], &[]).await;
        let executor = executor(dir.path(), port);
        let (_listening, open) = listener();

        assert_eq!(probe_port(&executor, "127.0.0.1", open).await, PortProbe::Open);
        assert_eq!(
            probe_port(&executor, "127.0.0.1", unused_port()).await,
            PortProbe::Closed
        );
        // TEST-NET-1 never answers.
        assert_eq!(probe_port(&executor, "192.0.2.1", 2377).await, PortProbe::Closed);
    }

    #[tokio::test]
    async fn without_forwarding_the_host_runs_nc() {
        if !sshd::installed() || !std::path::Path::new("/usr/bin/nc").exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (_sshd, port) = sshd::start(dir.path(), &["ed25519"], &["AllowTcpForwarding=no"]).await;
        let executor = executor(dir.path(), port);
        let (_listening, open) = listener();

        assert_eq!(probe_port(&executor, "127.0.0.1", open).await, PortProbe::Open);
        assert_eq!(
            probe_port(&executor, "127.0.0.1", unused_port()).await,
            PortProbe::Closed
        );
    }
}
