//! `deploy/openoxide-panel` against stub `docker`, `systemctl`, `sudo` and `journalctl`, so no real service is touched.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use tempfile::TempDir;

/// Records every call, lists the container named by `SWARM` or `COMPOSE`, and echoes what `exec` receives.
const DOCKER: &str = r#"
echo "docker $*" >> "$LOG"
case "$1" in
    info) exit 0 ;;
    ps)
        case "$*" in
            *com.docker.swarm.service.name=openoxide-panel_panel*) echo "${SWARM:-}" ;;
            *com.docker.compose.service=panel*) echo "${COMPOSE:-}" ;;
        esac ;;
    exec)
        for arg in "$@"; do printf '[%s]' "$arg"; done; echo
        case "$2" in -i*) cat ;; esac
        exit "${EXIT:-0}" ;;
    logs) echo "docker logs" ;;
esac
"#;
const SYSTEMCTL: &str = r#"echo "${BINARY_DIR:-}""#;
const SUDO: &str = r#"echo "sudo $*" >> "$LOG"; exec "$@""#;
const JOURNALCTL: &str = r#"echo "journalctl $*""#;

struct Machine {
    root: TempDir,
    env: Vec<(&'static str, String)>,
}

impl Machine {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("bin")).unwrap();
        let machine = Self { root, env: Vec::new() };
        for (name, body) in [
            ("docker", DOCKER),
            ("systemctl", SYSTEMCTL),
            ("sudo", SUDO),
            ("journalctl", JOURNALCTL),
        ] {
            machine.script(&machine.root.path().join("bin").join(name), body);
        }
        machine
    }

    fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.env.push((name, value.into()));
        self
    }

    fn binary_install(self) -> Self {
        let dir = self.root.path().join("opt openoxide");
        std::fs::create_dir(&dir).unwrap();
        self.script(
            &dir.join("openoxide-laravel"),
            r#"pwd; for arg in "$@"; do printf '[%s]' "$arg"; done; echo; exit "${EXIT:-0}""#,
        );
        let dir = dir.to_str().unwrap().to_string();
        self.with("BINARY_DIR", dir)
    }

    fn script(&self, path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.pipe(arguments, "")
    }

    fn pipe(&self, arguments: &[&str], input: &str) -> Output {
        let mut child = Command::new("sh")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/openoxide-panel"))
            .args(arguments)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.path().join("bin").display()),
            )
            .env("LOG", self.root.path().join("calls"))
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The script may exit without reading its input.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.path().join("calls")).unwrap_or_default()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_container_install_runs_the_entrypoint_in_its_panel_container() {
    for (variable, id) in [("SWARM", "swarm-task"), ("COMPOSE", "compose-panel")] {
        let machine = Machine::new().with(variable, id);
        let output = machine.run(&["reset-password", "a b@example.com"]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(
            stdout(&output),
            format!("[exec][-i][{id}][openoxide-entrypoint][reset-password][a b@example.com]\n")
        );
    }
}

#[test]
fn a_binary_install_runs_in_its_directory() {
    let machine = Machine::new().binary_install().with("EXIT", "3");
    let output = machine.run(&["user:list", "two words"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("opt openoxide\n[user:list][two words]"), "{text}");
}

#[test]
fn piped_input_and_the_exit_code_pass_through_and_the_password_stays_out_of_argv() {
    let machine = Machine::new().with("SWARM", "task").with("EXIT", "7");
    let output = machine.pipe(&["reset-password", "--password-stdin"], "s3cret-password\n");
    assert_eq!(output.status.code(), Some(7));
    assert!(stdout(&output).ends_with("s3cret-password\n"));
    assert!(!machine.calls().contains("s3cret-password"), "{}", machine.calls());
}

#[test]
fn help_never_reaches_the_panel() {
    for arguments in [&[][..], &["-h"], &["--help"], &["help"]] {
        let machine = Machine::new().with("SWARM", "task");
        let output = machine.run(arguments);
        assert!(output.status.success());
        assert!(stdout(&output).starts_with("Usage: openoxide-panel"));
        assert_eq!(machine.calls(), "");
    }
    let machine = Machine::new().with("SWARM", "task");
    machine.run(&["help", "status"]);
    assert!(machine.calls().contains("openoxide-entrypoint help status"));
}

#[test]
fn processes_the_panel_runs_itself_are_refused() {
    for command in ["serve", "serve:all", "queue:work", "schedule:work", "update:run", "-q"] {
        let machine = Machine::new().with("SWARM", "task");
        let output = machine.run(&[command]);
        assert!(!output.status.success(), "{command}");
        assert_eq!(machine.calls(), "", "{command}");
    }
}

#[test]
fn no_install_and_several_installs_are_clear_errors() {
    let none = Machine::new().run(&["status"]);
    assert!(!none.status.success());
    assert!(stderr(&none).contains("no running panel"), "{}", stderr(&none));

    let machine = Machine::new().with("SWARM", "task").with("COMPOSE", "panel");
    let several = machine.run(&["status"]);
    assert!(!several.status.success());
    assert!(stderr(&several).contains("swarm docker"), "{}", stderr(&several));
    assert!(!machine.calls().contains("docker exec"));

    let machine = machine.with("OPENOXIDE_INSTALL_MODE", "docker");
    assert!(stdout(&machine.run(&["status"])).contains("[panel]"));

    let stopped = Machine::new().with("OPENOXIDE_INSTALL_MODE", "swarm").run(&["status"]);
    assert!(stderr(&stopped).contains("the swarm panel is not running"));
    let typo = Machine::new().with("OPENOXIDE_INSTALL_MODE", "k8s").run(&["status"]);
    assert!(stderr(&typo).contains("must be swarm, docker or binary"));
}

#[test]
fn logs_come_from_docker_or_the_journal() {
    let machine = Machine::new().with("SWARM", "task");
    assert!(machine.run(&["logs", "--tail", "5"]).status.success());
    assert!(
        machine.calls().contains("docker logs --tail 5 task"),
        "{}",
        machine.calls()
    );

    let binary = Machine::new().binary_install().run(&["logs", "-f"]);
    assert_eq!(stdout(&binary), "journalctl -u openoxide -f\n");
}

#[test]
fn the_old_openoxide_name_still_recovers_a_locked_out_owner_with_a_deprecation_note() {
    let machine = Machine::new().with("SWARM", "task");
    let bin = machine.root.path().join("bin");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/openoxide-panel");
    std::fs::copy(&script, bin.join("openoxide-panel")).unwrap();
    std::fs::copy(&script, bin.join("openoxide")).unwrap();

    for command in ["reset-password", "user:list", "server:list"] {
        // Run through `sh`: executing a file another thread may still hold open is `Text file busy`.
        let output = Command::new("sh")
            .arg(bin.join("openoxide"))
            .arg(command)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("LOG", machine.root.path().join("calls"))
            .env("SWARM", "task")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stdout(&output).contains(&format!("[openoxide-entrypoint][{command}]")));
        assert!(stderr(&output).contains("deprecated"), "{}", stderr(&output));
    }
}
