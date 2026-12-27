//! A real, unprivileged `sshd` on loopback. Tests are skipped where there is none.

use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const SSHD: &str = "/usr/sbin/sshd";

pub struct Sshd(Child);

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn installed() -> bool {
    let installed = Path::new(SSHD).exists();
    if !installed {
        eprintln!("skipped: {SSHD} is not installed");
    }
    installed
}

fn keygen(path: &Path, kind: &str) {
    let status = Command::new("ssh-keygen")
        .args(["-q", "-N", "", "-t", kind, "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// Starts sshd with its files in `dir`, authorizing one new key of each of `keys`, saved as
/// `dir/<kind>`. The host key is `dir/host`. Resolves to the server and its port.
pub async fn start(dir: &Path, keys: &[&str], options: &[&str]) -> (Sshd, u16) {
    keygen(&dir.join("host"), "ed25519");
    let mut authorized = String::new();
    for kind in keys {
        keygen(&dir.join(kind), kind);
        authorized += &std::fs::read_to_string(dir.join(format!("{kind}.pub"))).unwrap();
    }
    std::fs::write(dir.join("authorized"), authorized).unwrap();

    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut command = Command::new(SSHD);
    command
        .args(["-D", "-f", "/dev/null", "-p", &port.to_string()])
        .args(["-o", "ListenAddress=127.0.0.1", "-o", "UsePAM=no"])
        .args(["-o", "StrictModes=no", "-o", "PidFile=none"])
        .arg("-h")
        .arg(dir.join("host"))
        .arg("-o")
        .arg(format!("AuthorizedKeysFile={}", dir.join("authorized").display()));
    for option in options {
        command.args(["-o", option]);
    }
    let server = Sshd(command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (server, port)
}
