//! Runs the compiled backup and restore scripts under the images' own `sh`.
//! Needs Docker: `cargo test -p platform --test backup_container_shell -- --ignored`

use platform::utils::backup::database::dumper::{ContainerTarget, DatabaseDumper, DbCredentials};
use platform::utils::exec::{CommandExecutor, LocalExecutor};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const PASSWORD: &str = "pw";

struct Container(String);

impl Container {
    fn start(image: &str, env: &[&str]) -> Self {
        let mut args = vec!["run", "-d", "--rm"];
        for pair in env {
            args.extend(["-e", pair]);
        }
        args.push(image);
        let out = Command::new("docker").args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Self(String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    fn sh(&self, script: &str, stdin: &[u8]) -> Output {
        let password = format!("MYSQL_PWD={PASSWORD}");
        let mut child = Command::new("docker")
            .args(["exec", "-i", "-e", &password, &self.0, "sh", "-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(stdin);
        child.wait_with_output().unwrap()
    }

    fn ok(&self, script: &str, stdin: &[u8]) -> Vec<u8> {
        let out = self.sh(script, stdin);
        assert!(
            out.status.success(),
            "{script}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    fn wait_for(&self, script: &str) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !self.sh(script, b"").status.success() {
            assert!(Instant::now() < deadline, "database did not become ready");
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", "-v", &self.0]).output();
    }
}

fn creds() -> DbCredentials {
    DbCredentials {
        user: "root".into(),
        password: PASSWORD.into(),
        database: "shop".into(),
    }
}

fn target() -> ContainerTarget {
    ContainerTarget {
        service_name: "svc".into(),
    }
}

fn scripts(dumper: &DatabaseDumper) -> (String, String) {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    (
        dumper.inner_dump_command(&executor),
        dumper.inner_restore_command(&executor),
    )
}

#[test]
#[ignore = "needs Docker"]
fn mariadb_11_backs_up_and_restores() {
    let db = Container::start("mariadb:11", &["MARIADB_ROOT_PASSWORD=pw", "MARIADB_DATABASE=shop"]);
    // TCP only answers once the image's init server has been replaced.
    db.wait_for("mariadb -h 127.0.0.1 -uroot shop -e 'select 1'");
    db.ok(
        "mariadb -uroot shop -e 'create table t(v int); insert into t values (7)'",
        b"",
    );

    let (dump, restore) = scripts(&DatabaseDumper::MariaDb {
        creds: creds(),
        target: target(),
    });
    let backup = db.ok(&dump, b"");
    db.ok("mariadb -uroot shop -e 'drop table t'", b"");
    db.ok(&restore, &backup);
    assert_eq!(db.ok("mariadb -uroot -N shop -e 'select v from t'", b""), b"7\n");

    assert!(!db.sh(&restore, b"not gzip").status.success());
    db.ok("mariadb -uroot -e 'drop database shop'", b"");
    assert!(!db.sh(&dump, b"").status.success());
}

#[test]
#[ignore = "needs Docker"]
fn mongo_8_backs_up_and_restores() {
    let db = Container::start(
        "mongo:8",
        &["MONGO_INITDB_ROOT_USERNAME=root", "MONGO_INITDB_ROOT_PASSWORD=pw"],
    );
    let shell = "mongosh --quiet -u root -p pw --authenticationDatabase admin shop --eval";
    db.wait_for(&format!(
        "sleep 3 && {shell} 'db.runCommand({{ping:1}})' --host \"$(hostname -i)\""
    ));
    db.ok(&format!("{shell} 'db.t.insertOne({{v:7}})'"), b"");

    let (dump, restore) = scripts(&DatabaseDumper::Mongo {
        creds: creds(),
        target: target(),
    });
    let backup = db.ok(&dump, b"");
    db.ok(&format!("{shell} 'db.t.drop()'"), b"");
    db.ok(&restore, &backup);
    assert_eq!(db.ok(&format!("{shell} 'db.t.findOne().v'"), b""), b"7\n");

    assert!(!db.sh(&restore, b"not an archive").status.success());
}

#[test]
#[ignore = "needs Docker"]
fn pipe_status_is_checked_under_dash_without_pipefail() {
    use platform::utils::exec::ScriptPipeline;

    let shell = Container::start("mariadb:11", &["MARIADB_ROOT_PASSWORD=pw"]);
    let run = |from: &str, into: &str| {
        shell
            .sh(&ScriptPipeline::new().piped(from, into).compile(), b"")
            .status
            .success()
    };
    assert!(run("echo hi", "cat"));
    assert!(!run("false", "cat"));
    assert!(!run("echo hi", "false"));
}
