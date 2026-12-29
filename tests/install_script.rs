//! `install.sh` helpers run for real against stub package managers, on a `PATH` holding nothing else.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const INSTALLER: &str = include_str!("../install.sh");

/// The installer's own text from the line starting with `from` up to the one starting with `to`.
fn section(from: &str, to: &str) -> &'static str {
    let start = INSTALLER.find(from).unwrap_or_else(|| panic!("no {from}"));
    let end = INSTALLER.find(to).unwrap_or_else(|| panic!("no {to}"));
    &INSTALLER[start..end]
}

fn stub(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A machine whose only programs are the stubs given, plus `uname`, `env` and `id`.
struct Machine {
    dir: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for tool in ["uname", "env", "id"] {
            std::os::unix::fs::symlink(Path::new("/usr/bin").join(tool), dir.path().join(tool)).unwrap();
        }
        Self { dir }
    }

    /// A command that records how it was called and fails when `fails_on` is among the arguments.
    fn records(&self, name: &str, fails_on: &str) {
        let log = self.dir.path().join("calls").display().to_string();
        stub(
            self.dir.path(),
            name,
            &format!("echo \"{name} $*\" >> {log}\ncase \" $* \" in *\" {fails_on} \"*) exit 1 ;; esac"),
        );
    }

    fn has(&self, name: &str) {
        stub(self.dir.path(), name, "exit 0");
    }

    fn run(&self, call: &str) -> (String, String) {
        let script = format!(
            "set -Eeuo pipefail\nsudo=''\narch=x86_64\ntmp_dir={tmp}\n\
             warn() {{ echo \"warning: $*\"; }}\nnote() {{ echo \"$*\"; }}\n\
             die() {{ echo \"error: $*\"; exit 1; }}\nneed() {{ command -v \"$1\" >/dev/null || die \"$1 is required\"; }}\n\
             {helpers}{tools}\n{call}\necho finished\n",
            tmp = self.dir.path().display(),
            helpers = section(
                "# Run privileged commands directly as root",
                "# Keep in step with `HostTool`"
            ),
            tools = section("nixpacks_version=", "# Enrolls this machine as a server"),
        );
        let output = Command::new("/bin/bash")
            .args(["-c", &script])
            .env_clear()
            .env("PATH", self.dir.path())
            .output()
            .unwrap();
        let printed = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success() && printed.ends_with("finished\n"),
            "{printed}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let calls = std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default();
        (printed, calls)
    }
}

#[test]
fn the_installer_is_valid_bash() {
    for script in ["install.sh", "uninstall.sh"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(script);
        assert!(
            Command::new("bash").arg("-n").arg(path).status().unwrap().success(),
            "{script}"
        );
    }
}

#[test]
fn every_package_manager_installs_the_missing_host_tools_under_its_own_names() {
    let managers = [
        (
            "apt-get",
            "apt-get install -y openssh-client",
            "apt-get install -y iproute2",
        ),
        ("dnf", "dnf install -y openssh-clients", "dnf install -y iproute\n"),
        ("yum", "yum install -y openssh-clients", "yum install -y iproute\n"),
        (
            "apk",
            "apk add --no-cache openssh-client",
            "apk add --no-cache iproute2",
        ),
        (
            "zypper",
            "zypper --non-interactive install openssh-clients",
            "zypper --non-interactive install iproute2",
        ),
        (
            "pacman",
            "pacman -S --noconfirm --needed openssh\n",
            "pacman -S --noconfirm --needed iproute2",
        ),
    ];
    for (manager, ssh, ss) in managers {
        let machine = Machine::new();
        machine.records(manager, "nothing");
        let (_, calls) = machine.run("install_host_tools");
        for package in [
            "ca-certificates",
            "curl",
            "git",
            "openssl",
            "tar",
            "gzip",
            "unzip",
            "rclone",
        ] {
            assert!(calls.contains(&format!(" {package}\n")), "{manager} {package}: {calls}");
        }
        assert!(calls.contains(ssh) && calls.contains(ss), "{manager}: {calls}");
    }
}

#[test]
fn a_tool_that_cannot_be_installed_is_a_warning_and_the_rest_still_install() {
    let machine = Machine::new();
    machine.records("dnf", "rclone");
    machine.has("git");
    let (printed, calls) = machine.run("install_host_tools");

    assert!(calls.contains("dnf install -y epel-release"), "{calls}");
    assert!(calls.contains("dnf install -y unzip"), "{calls}");
    assert!(!calls.contains(" git\n"), "{calls}");
    assert!(printed.contains("warning: could not install rclone"), "{printed}");
    // No curl appeared, so the release downloads fail too, without stopping anything.
    assert!(printed.contains("warning: could not install pack"), "{printed}");
}

#[test]
fn a_machine_without_a_supported_package_manager_is_told_what_to_install() {
    let (printed, _) = Machine::new().run("install_host_tools");
    assert!(printed.contains("install git yourself"), "{printed}");
}

#[test]
fn a_docker_that_cannot_be_installed_does_not_stop_enrollment() {
    let (printed, _) = Machine::new().run("install_agent_docker");
    assert!(printed.contains("warning: Docker could not be set up"), "{printed}");
}

#[test]
fn a_working_docker_is_left_alone() {
    let machine = Machine::new();
    machine.records("docker", "nothing");
    let (printed, calls) = machine.run("install_agent_docker");

    assert!(!printed.contains("warning"), "{printed}");
    for line in calls.lines() {
        assert!(line == "docker info" || line == "docker compose version", "{calls}");
    }
}
