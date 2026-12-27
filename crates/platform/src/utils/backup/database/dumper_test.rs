use super::*;
use os::exec::LocalExecutor;

fn executor() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

fn pg(user: &str, password: &str, db: &str) -> DatabaseDumper {
    DatabaseDumper::Postgres {
        creds: DbCredentials {
            user: user.into(),
            password: password.into(),
            database: db.into(),
        },
        target: ContainerTarget {
            service_name: "svc".into(),
        },
    }
}

fn mysql(user: &str, password: &str, db: &str) -> DatabaseDumper {
    DatabaseDumper::Mysql {
        creds: DbCredentials {
            user: user.into(),
            password: password.into(),
            database: db.into(),
        },
        target: ContainerTarget {
            service_name: "svc".into(),
        },
    }
}

#[test]
fn single_quote_in_credential_cannot_break_out() {
    // Gate G3: a `'` in a username must stay inside its own quoted word
    // in the container shell.
    let dump = pg("o'brien", "ignored", "orders").inner_dump_command(&executor());
    assert!(
        dump.contains("'-U' \"o'brien\""),
        "username not safely quoted, got: {dump}"
    );
    // The injected fragment must not survive as bare shell syntax.
    assert!(!dump.contains("o'brien '--no-password'"));
}

#[test]
fn normal_credentials_are_wrapped_intact() {
    let dump = pg("app", "p@ss w0rd", "mydb").inner_dump_command(&executor());
    assert!(dump.contains("'-U' 'app'"));
    assert!(dump.contains("'mydb' || echo $? >&4; } | { gzip"));
}

#[test]
fn mysql_password_never_appears_in_dump_argv() {
    let dump = mysql("app", "s3cr3t", "orders").inner_dump_command(&executor());
    assert!(!dump.contains("s3cr3t"), "password leaked into script: {dump}");
    assert_eq!(
        mysql("app", "s3cr3t", "orders").secret_env(),
        Some(("MYSQL_PWD", "s3cr3t".into()))
    );
}

/// The POSIX status check `ScriptPipeline::piped` renders around `from | into`.
fn checked(from: &str, into: &str) -> String {
    format!(
        "{{\nexec 3>&1\nfailed=$({{ {{ {from} || echo $? >&4; }} | {{ {into} || echo $? >&4; }} >&3; }} 4>&1)\n[ -z \"$failed\" ] || exit 1\n}}\n"
    )
}

/// Runs a script the way the host executor does: fed to `sh` over stdin.
fn sh_status(script: &str) -> i32 {
    use std::io::Write;
    let mut child = std::process::Command::new("sh")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    child.wait().unwrap().code().unwrap()
}

#[test]
fn a_failure_on_either_side_of_a_pipe_fails_the_script() {
    let status = |from, into| sh_status(&ScriptPipeline::new().piped(from, into).compile());
    assert_eq!(status("true", "cat"), 0);
    assert_eq!(status("false", "cat"), 1);
    assert_eq!(status("true", "false"), 1);
    // A first stage that drains stdin must not swallow the status check.
    assert_eq!(status("cat", "false"), 1);
}

fn creds(user: &str, password: &str, database: &str) -> DbCredentials {
    DbCredentials {
        user: user.into(),
        password: password.into(),
        database: database.into(),
    }
}

fn target() -> ContainerTarget {
    ContainerTarget {
        service_name: "svc".into(),
    }
}

#[test]
fn golden_generated_scripts_for_every_engine() {
    let e = executor();

    let dump = |d: &DatabaseDumper| d.inner_dump_command(&e);
    let restore = |d: &DatabaseDumper| d.inner_restore_command(&e);
    let check = |d: &DatabaseDumper| d.connection_check_command();

    let postgres = pg("app", "pw", "mydb");
    assert_eq!(
        dump(&postgres),
        format!(
            "set -e\n{}",
            checked(
                "pg_dump '-Fc' '--no-acl' '--no-owner' '-h' 'localhost' '-U' 'app' '--no-password' 'mydb'",
                "gzip"
            )
        )
    );
    assert_eq!(
        restore(&postgres),
        format!(
            "set -e\n{}",
            checked(
                "gunzip",
                "pg_restore '-U' 'app' '-d' 'mydb' '-O' '--clean' '--if-exists'"
            )
        )
    );
    assert_eq!(
        check(&postgres),
        "set -e\npg_isready '-h' 'localhost' '-U' 'app' '-d' 'mydb'\n"
    );

    let mysql = mysql("app", "pw", "orders");
    assert_eq!(
        dump(&mysql),
        format!(
            "set -e\n{}",
            checked(
                "mysqldump '--default-character-set=utf8mb4' '-u' 'root' '--single-transaction' '--no-tablespaces' '--routines' '--quick' 'orders'",
                "gzip"
            )
        )
    );
    assert_eq!(
        restore(&mysql),
        format!("set -e\n{}", checked("gunzip", "mysql '-u' 'root' 'orders'"))
    );
    assert_eq!(check(&mysql), "set -e\nmysqladmin '-u' 'root' 'ping'\n");

    let mariadb = DatabaseDumper::MariaDb {
        creds: creds("maria", "pw", "shop"),
        target: target(),
    };
    assert_eq!(
        dump(&mariadb),
        format!(
            "set -e\n{}",
            checked(
                "mariadb-dump '--user=maria' '--single-transaction' '--routines' '--quick' '--databases' 'shop'",
                "gzip"
            )
        )
    );
    assert_eq!(
        restore(&mariadb),
        format!("set -e\n{}", checked("gunzip", "mariadb '-u' 'maria' 'shop'"))
    );
    assert_eq!(check(&mariadb), "set -e\nmariadb-admin '--user=maria' 'ping'\n");

    let mongo = DatabaseDumper::Mongo {
        creds: creds("mongo", "pw", "logs"),
        target: target(),
    };
    assert_eq!(
        dump(&mongo),
        "set -e\nmongodump '-d' 'logs' '-u' 'mongo' '-p' 'pw' '--archive' '--authenticationDatabase' 'admin' '--gzip'\n"
    );
    assert_eq!(
        restore(&mongo),
        "set -e\nmongorestore '--username' 'mongo' '--password' 'pw' '--authenticationDatabase' 'admin' '--db' 'logs' '--archive' '--gzip' '--drop'\n"
    );
    assert_eq!(
        check(&mongo),
        "set -e\nmongosh '--quiet' '-u' 'mongo' '-p' 'pw' '--eval' 'db.runCommand({ping:1}).ok' '--authenticationDatabase' 'admin'\n"
    );

    let libsql = DatabaseDumper::LibSql {
        database: "main".into(),
        target: target(),
    };
    assert_eq!(
        dump(&libsql),
        format!(
            "set -e\n{}",
            checked("tar '-cf' '-' '-C' '/var/lib/sqld' 'main'", "gzip")
        )
    );
    assert_eq!(
        restore(&libsql),
        format!("set -e\n{}", checked("gunzip", "tar '-xf' '-' '-C' '/var/lib/sqld'"))
    );
    assert_eq!(check(&libsql), "set -e\ntest '-d' '/var/lib/sqld'\n");

    let redis = DatabaseDumper::Redis {
        target: target(),
        password: None,
    };
    assert_eq!(
        dump(&redis),
        format!(
            "set -e\nredis-cli 'BGSAVE'\nsleep '1'\n{}",
            checked("cat '/data/dump.rdb'", "gzip")
        )
    );
    assert_eq!(restore(&redis), "set -e\ngunzip > '/data/dump.rdb'\n");
    assert_eq!(check(&redis), "set -e\nredis-cli 'PING'\n");
}

#[test]
fn containers_are_found_by_swarm_label_name_or_openoxide_labels() {
    let dumper = DatabaseDumper::Postgres {
        creds: DbCredentials {
            user: "u".into(),
            password: "p".into(),
            database: "d".into(),
        },
        target: ContainerTarget {
            service_name: "openoxide-svc-12".into(),
        },
    };
    let filters: Vec<String> = dumper.container_filters().iter().map(ToString::to_string).collect();
    assert_eq!(
        filters,
        [
            "label=com.docker.swarm.service.name=openoxide-svc-12",
            "name=^openoxide-svc-12$",
            "label=io.openoxide.service=openoxide-svc-12",
            "label=openoxide.service_id=12",
        ]
    );
    assert_eq!(pg("u", "p", "d").container_filters().len(), 3);
}

#[test]
fn a_redis_password_travels_in_the_environment() {
    let redis = DatabaseDumper::Redis {
        target: target(),
        password: Some("s3cret".into()),
    };
    assert_eq!(redis.secret_env(), Some(("REDISCLI_AUTH", "s3cret".into())));
    assert!(!redis.inner_dump_command(&executor()).contains("s3cret"));
}
