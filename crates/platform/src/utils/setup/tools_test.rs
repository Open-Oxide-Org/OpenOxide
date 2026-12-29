use super::*;
use std::process::Command;

fn script(tool: HostTool) -> String {
    let executor = CommandExecutor::Local(crate::utils::exec::LocalExecutor::new());
    tool.install_steps(&OsCli::new(&executor)).build_str()
}

fn every_tool() -> impl Iterator<Item = HostTool> {
    HostTool::REQUIRED.into_iter().chain(HostTool::OPTIONAL)
}

#[test]
fn every_tool_is_installed_only_when_missing_with_valid_shell() {
    for tool in every_tool() {
        let script = script(tool);
        assert!(script.contains("command -v"), "{script}");
        assert!(script.contains(tool.program()), "{script}");
        let checked = Command::new("sh").args(["-n", "-c", &script]).status().unwrap();
        assert!(checked.success(), "{script}");
    }
}

#[test]
fn a_tool_the_host_has_is_left_alone() {
    // `tar` is on every test machine, so the steps must run nothing and succeed.
    let script = format!("set -e\nexport PATH=\"$PATH\"\n{}", script(HostTool::Tar));
    let output = Command::new("sh").args(["-c", &script]).output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn packages_cover_apt_and_dnf_names() {
    let ssh = script(HostTool::Ssh);
    assert!(ssh.contains("openssh-client"), "{ssh}");
    assert!(ssh.contains("openssh-clients"), "{ssh}");
    let rclone = script(HostTool::Rclone);
    assert!(rclone.contains("epel-release"), "{rclone}");
    let git = script(HostTool::Git);
    assert!(git.contains("apt-get") && git.contains("dnf"), "{git}");
}

#[test]
fn build_tools_download_the_pinned_release_for_both_architectures() {
    let nixpacks = script(HostTool::Nixpacks);
    for arch in ["x86_64", "aarch64"] {
        let asset = format!("nixpacks-v{NIXPACKS_VERSION}-{arch}-unknown-linux-musl.tar.gz");
        assert!(nixpacks.contains(&asset), "{nixpacks}");
    }
    let railpack = script(HostTool::Railpack);
    for arch in ["x86_64", "arm64"] {
        let asset = format!("railpack-v{RAILPACK_VERSION}-{arch}-unknown-linux-musl.tar.gz");
        assert!(railpack.contains(&asset), "{railpack}");
    }
    let pack = script(HostTool::Pack);
    assert!(pack.contains(&format!("pack-v{PACK_VERSION}-linux")), "{pack}");
}

#[test]
fn a_hosts_missing_program_error_names_the_tool() {
    for tool in every_tool() {
        let error = format!("spawn: `{}` not found", tool.program());
        assert_eq!(HostTool::from_missing(&error), Some(tool));
    }
    assert_eq!(HostTool::from_missing("spawn: `docker` not found"), None);
    assert_eq!(HostTool::from_missing("denied: `git` is not allow-listed"), None);
}

#[test]
fn the_agent_installer_pins_the_same_versions() {
    let installer = include_str!("../../../../../install.sh");
    for pin in [
        format!("nixpacks_version={NIXPACKS_VERSION}"),
        format!("railpack_version={RAILPACK_VERSION}"),
        format!("pack_version={PACK_VERSION}"),
    ] {
        assert!(installer.contains(&pin), "{pin}");
    }
}

/// The real steps against a stub `apt-get`, on a `PATH` holding nothing else.
#[test]
fn a_missing_package_is_installed_and_a_failed_install_fails_only_its_script() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let apt = dir.path().join("apt-get");
    let calls = dir.path().join("calls");
    std::fs::write(
        &apt,
        format!(
            "#!/bin/sh\necho \"$*\" >> {}\ncase \" $* \" in *\" git \"*) exit 1 ;; esac\n",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&apt, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |tool: HostTool| {
        // The lookup also searches the system directories, where this machine's own tools are.
        let lookup = format!("if ! command -v {} >/dev/null; then", tool.program());
        let script = script(tool)
            .lines()
            .map(|line| if line.starts_with("if ! PATH=") { &lookup } else { line })
            .collect::<Vec<_>>()
            .join("\n");
        Command::new("/bin/sh")
            .args(["-c", &format!("set -e\n{script}")])
            .env_clear()
            .env("PATH", dir.path())
            .status()
            .unwrap()
            .success()
    };

    assert!(run(HostTool::Unzip));
    assert!(!run(HostTool::Git));
    let calls = std::fs::read_to_string(calls).unwrap();
    assert!(calls.contains("install -y unzip"), "{calls}");
}
