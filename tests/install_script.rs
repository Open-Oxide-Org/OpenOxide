//! `install.sh` and `agent-install.sh`, run for real.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn stub(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_installer_is_valid_bash() {
    for script in ["install.sh", "agent-install.sh", "uninstall.sh"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(script);
        assert!(
            Command::new("bash").arg("-n").arg(path).status().unwrap().success(),
            "{script}"
        );
    }
}

#[test]
fn install_sh_agent_runs_the_agent_installer_beside_it() {
    let output = Command::new("bash")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
        .args(["--agent", "https://panel.example.com"])
        .env_remove("OPENOXIDE_JOIN_TOKEN")
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("set OPENOXIDE_JOIN_TOKEN"));
}

#[test]
fn a_piped_install_sh_agent_downloads_the_agent_installer_and_passes_the_panel_on() {
    let dir = tempfile::tempdir().unwrap();
    stub(
        dir.path(),
        "curl",
        "for out; do :; done\necho \"echo fetched $2 then ran with \\$*\" > \"$out\"",
    );
    let path = format!("{}:{}", dir.path().display(), std::env::var("PATH").unwrap());
    let script = std::fs::File::open(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh")).unwrap();

    let output = Command::new("bash")
        .args(["-s", "--", "--agent", "https://panel.example.com"])
        .env("PATH", path)
        .stdin(script)
        .output()
        .unwrap();

    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(printed.contains("/master/agent-install.sh"), "{printed}");
    assert!(printed.ends_with("ran with https://panel.example.com\n"), "{printed}");
}
