//! What the exec allow-list lets through.
mod common;
use host_runner::capabilities::exec::{self, ExecError};
use std::time::Duration;

#[test]
fn exec_capability_allow_list() {
    let tmp = tempfile::tempdir().unwrap();
    let policy = common::policy(tmp.path());
    let run = |json: String| {
        let request = serde_json::from_str(&json).unwrap();
        exec::run(&policy, &request, Duration::from_secs(10), 1 << 20)
    };

    let ok = run(r#"{"program":"test","args":["-d","/tmp"]}"#.into());
    assert!(matches!(&ok, Ok(out) if out.exit == 0), "{ok:?}");

    for denied in [
        r#"{"program":"sh","args":["-c","id"]}"#.to_string(),
        r#"{"program":"rm","args":["-rf","/"]}"#.to_string(),
        r#"{"program":"docker","args":["system","prune"]}"#.to_string(),
        r#"{"program":"git","args":["-c","core.sshCommand=x","fetch"]}"#.to_string(),
        r#"{"program":"tee","args":["/etc/passwd"]}"#.to_string(),
        format!(r#"{{"program":"tee","args":["{}/../escape"]}}"#, tmp.path().display()),
    ] {
        let out = run(denied.clone());
        assert!(matches!(out, Err(ExecError::Denied(_))), "{denied} -> {out:?}");
    }

    // Archive commands are confined to the one form a Drop deployment uses, inside the writable roots.
    let root = tmp.path().display();
    for denied in [
        format!(r#"{{"program":"tar","args":["-xf","{root}/a.tar","-C","/etc"]}}"#),
        format!(r#"{{"program":"tar","args":["-xf","{root}/a.tar","-C","{root}","--to-command=id"]}}"#),
        format!(r#"{{"program":"tar","args":["-cf","{root}/a.tar","-C","{root}"]}}"#),
        format!(r#"{{"program":"unzip","args":["-o","-q","{root}/a.zip","-d","/etc"]}}"#),
        format!(r#"{{"program":"unzip","args":["-o","-q","/etc/a.zip","-d","{root}"]}}"#),
        format!(r#"{{"program":"rm","args":["-rf","{root}"]}}"#),
        format!(r#"{{"program":"rm","args":["-rf","{root}/../x"]}}"#),
        format!(r#"{{"program":"rm","args":["-rf","{root}/a","{root}/b"]}}"#),
    ] {
        let out = run(denied.clone());
        assert!(matches!(out, Err(ExecError::Denied(_))), "{denied} -> {out:?}");
    }
    let build = tmp.path().join("build");
    std::fs::create_dir_all(&build).unwrap();
    std::fs::write(build.join("f"), "x").unwrap();
    let ok = run(format!(r#"{{"program":"rm","args":["-rf","{}"]}}"#, build.display()));
    assert!(ok.is_ok() && !build.exists(), "{ok:?}");

    let target = tmp.path().join("written.txt");
    let ok = run(format!(
        r#"{{"program":"tee","args":["{}"],"stdin":"hello"}}"#,
        target.display()
    ));
    assert!(ok.is_ok(), "{ok:?}");
    assert_eq!(std::fs::read_to_string(target).unwrap(), "hello");
}

#[test]
fn git_accepts_only_the_safe_directory_pair_inside_its_roots() {
    use host_runner::capabilities::exec::{ExecRequest, Policy, validate};

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("apps");
    std::fs::create_dir_all(root.join("1")).unwrap();
    std::os::unix::fs::symlink(tmp.path(), root.join("escape")).unwrap();
    let policy = Policy {
        fs_roots: vec![root.clone()],
        ..Default::default()
    };
    let denied = |args: &[&str]| {
        let request = ExecRequest {
            program: "git".into(),
            args: args.iter().map(ToString::to_string).collect(),
            stdin: None,
            timeout_ms: None,
            cwd: None,
            stream: false,
        };
        matches!(validate(&policy, &request), Err(ExecError::Denied(_)))
    };
    let dir = root.join("1").display().to_string();
    let safe = format!("safe.directory={dir}");
    let outside = tmp.path().display().to_string();
    let linked = root.join("escape").display().to_string();
    let parent = format!("{dir}/../..");

    assert!(!denied(&["-c", &safe, "-C", &dir, "fetch", "--", "origin"]));
    for directory in [&outside, &linked, &parent] {
        let config = format!("safe.directory={directory}");
        assert!(denied(&["-c", &config, "-C", directory, "fetch"]), "{directory}");
    }
    assert!(denied(&["-c", "safe.directory=*", "-C", &dir, "fetch"]));
    assert!(denied(&["-c", "core.sshCommand=x", "-C", &dir, "fetch"]));
    assert!(denied(&["-c", &safe, "-C", &dir, "-c", "core.sshCommand=x", "fetch"]));
    assert!(denied(&["-c", &safe, "-C", &dir, "config"]));
    assert!(denied(&["-c", &safe, "-C", &dir]));
}

fn request(program: &str, args: &[&str]) -> host_runner::capabilities::exec::ExecRequest {
    host_runner::capabilities::exec::ExecRequest {
        program: program.into(),
        args: args.iter().map(ToString::to_string).collect(),
        stdin: None,
        timeout_ms: None,
        cwd: None,
        stream: false,
    }
}

fn is_denied(policy: &host_runner::capabilities::exec::Policy, program: &str, args: &[&str]) -> bool {
    use host_runner::capabilities::exec::validate;
    matches!(validate(policy, &request(program, args)), Err(ExecError::Denied(_)))
}

#[test]
fn git_accepts_repository_credentials_only_in_the_forms_the_panel_sends() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("apps");
    std::fs::create_dir_all(root.join("1")).unwrap();
    let policy = host_runner::capabilities::exec::Policy {
        fs_roots: vec![root.clone()],
        ..Default::default()
    };
    let dir = root.join("1").display().to_string();
    let safe = format!("safe.directory={dir}");
    let key = root.join("keys").join("git-1").display().to_string();
    let ssh = format!("core.sshCommand=ssh -i '{key}' -o StrictHostKeyChecking=accept-new");
    let bearer = "http.extraHeader=Authorization: Bearer abc";

    assert!(!is_denied(
        &policy,
        "git",
        &["-c", bearer, "clone", "--branch", "main", "https://x/y.git", &dir]
    ));
    assert!(!is_denied(
        &policy,
        "git",
        &["-c", &safe, "-C", &dir, "-c", bearer, "fetch", "--", "u", "main"]
    ));
    assert!(!is_denied(&policy, "git", &["-c", &ssh, "clone", "git@x:y.git", &dir]));
    assert!(!is_denied(
        &policy,
        "git",
        &["-c", &safe, "-C", &dir, "-c", bearer, "submodule", "update", "--init"]
    ));

    let outside_key = "core.sshCommand=ssh -i '/etc/shadow' -o StrictHostKeyChecking=accept-new";
    let injected = format!("core.sshCommand=ssh -i '{key}' -o ProxyCommand=id -o StrictHostKeyChecking=accept-new");
    assert!(is_denied(&policy, "git", &["-c", outside_key, "clone", "u"]));
    assert!(is_denied(&policy, "git", &["-c", &injected, "clone", "u"]));
    assert!(is_denied(
        &policy,
        "git",
        &["-c", "http.extraHeader=X-Evil: 1", "clone", "u"]
    ));
    assert!(is_denied(&policy, "git", &["-c", bearer, "-c", &ssh, "clone", "u"]));
    assert!(is_denied(
        &policy,
        "git",
        &["-c", &safe, "-C", &dir, "submodule", "foreach", "id"]
    ));
    assert!(is_denied(&policy, "git", &["-c", &safe, "-C", &dir, "submodule"]));
}

#[test]
fn env_only_wraps_allowed_programs_and_safe_variables() {
    use host_runner::capabilities::exec::{Policy, split_env};

    let policy = Policy::default();
    let (vars, inner) = split_env(&request("env", &["A=1", "B=x=y", "docker", "compose", "up"])).unwrap();
    assert_eq!(
        vars,
        [("A".to_string(), "1".to_string()), ("B".to_string(), "x=y".to_string())]
    );
    let inner = inner.unwrap();
    assert_eq!((inner.program.as_str(), inner.args.len()), ("docker", 2));

    assert!(!is_denied(&policy, "env", &["A=1", "docker", "version"]));
    for denied in [
        &["A=1"][..],
        &[][..],
        &["A=1", "sh", "-c", "id"][..],
        &["A=1", "env", "B=1", "docker", "ps"][..],
        &["LD_PRELOAD=/x.so", "docker", "ps"][..],
        &["PATH=/tmp", "docker", "ps"][..],
        &["DOCKER_HOST=tcp://evil", "docker", "ps"][..],
        &["GIT_SSH_COMMAND=id", "git", "fetch"][..],
        &["1A=1", "docker", "ps"][..],
        &["A=1", "docker", "system", "prune"][..],
    ] {
        assert!(is_denied(&policy, "env", denied), "{denied:?}");
    }
}

#[test]
fn buildpack_tools_may_only_build() {
    let tmp = tempfile::tempdir().unwrap();
    let policy = host_runner::capabilities::exec::Policy {
        tee_prefixes: vec![tmp.path().to_path_buf()],
        ..Default::default()
    };
    let plan = format!("{}/railpack-plan.json", tmp.path().display());

    for tool in ["nixpacks", "pack"] {
        assert!(is_denied(&policy, tool, &["config"]), "{tool}");
        assert!(is_denied(&policy, tool, &[]), "{tool}");
    }
    assert!(is_denied(&policy, "railpack", &["build", "."]));
    assert!(is_denied(
        &policy,
        "railpack",
        &["prepare", ".", "--plan-out", "/etc/plan.json"]
    ));
    // Allowed arguments reach the lookup of the binary, which is absent on a test machine.
    let reaches_lookup = |program: &str, args: &[&str]| {
        matches!(
            host_runner::capabilities::exec::validate(&policy, &request(program, args)),
            Ok(_) | Err(ExecError::Spawn(_))
        )
    };
    assert!(reaches_lookup("nixpacks", &["build", "/src", "--name", "app"]));
    assert!(reaches_lookup("pack", &["build", "app", "--path", "/src"]));
    assert!(reaches_lookup("railpack", &["prepare", "/src", "--plan-out", &plan]));
}

fn toolbox_policy(root: &std::path::Path) -> host_runner::capabilities::exec::Policy {
    host_runner::capabilities::exec::Policy {
        tee_prefixes: vec![root.to_path_buf()],
        toolbox: Some(host_runner::capabilities::toolbox::Toolbox {
            image: "openoxide-toolbox:latest".into(),
            container: "openoxide-toolbox".into(),
        }),
        ..Default::default()
    }
}

#[test]
fn rclone_reaches_only_the_panel_remotes_and_staged_files() {
    let tmp = tempfile::tempdir().unwrap();
    let policy = toolbox_policy(tmp.path());
    let staged = format!("{}/volume.tar", tmp.path().display());
    let allowed = |args: &[&str]| !is_denied(&policy, "rclone", args);

    assert!(allowed(&["version"]));
    assert!(allowed(&[
        "lsf",
        "--files-only",
        "--format=pst",
        "--separator=\t",
        "dest_s3:bucket/p/"
    ]));
    assert!(allowed(&["delete", "dest_s3:bucket/p/one.tar"]));
    assert!(allowed(&["copyto", &staged, "dest_s3:bucket/p/one.tar"]));
    assert!(allowed(&["copyto", "src_s3:bucket/p/one.tar", &staged]));

    assert!(!allowed(&["config", "show"]));
    assert!(!allowed(&["sync", "dest_s3:a", "dest_s3:b"]));
    assert!(!allowed(&["lsf", "--config=/etc/shadow", "dest_s3:b"]));
    assert!(!allowed(&["lsf", "--log-file=/etc/cron.d/x", "dest_s3:b"]));
    assert!(!allowed(&["lsf", "-P", "dest_s3:b"]));
    assert!(!allowed(&["lsf", "/etc"]));
    assert!(!allowed(&["lsf", "other:bucket"]));
    assert!(!allowed(&["delete", "/etc/passwd"]));
    assert!(!allowed(&["copyto", "/etc/shadow", "dest_s3:bucket/x"]));
    assert!(!allowed(&[
        "copyto",
        &format!("{}/../etc/shadow", tmp.path().display()),
        "dest_s3:x"
    ]));
}

#[test]
fn a_database_dump_is_staged_inside_the_data_roots_and_exec_ed_in_the_container() {
    let policy = toolbox_policy(std::path::Path::new("/opt/openoxide"));
    let staged = "/opt/openoxide/db/1/data/.openoxide-dump-1f";

    assert!(!is_denied(
        &policy,
        "docker",
        &[
            "container",
            "exec",
            "-i",
            "-e",
            "MYSQL_PWD=x",
            "abc123",
            "sh",
            "-c",
            "pg_dump > /tmp/x"
        ]
    ));
    assert!(!is_denied(
        &policy,
        "rclone",
        &["copyto", staged, "dest_s3:bucket/db/one.dump.gz"]
    ));
    assert!(!is_denied(
        &policy,
        "rclone",
        &["copyto", "src_s3:bucket/db/one.dump.gz", staged]
    ));
    assert!(!is_denied(&policy, "rm", &["-f", staged]));

    assert!(is_denied(
        &policy,
        "rclone",
        &["copyto", "/etc/shadow", "dest_s3:bucket/x"]
    ));
    assert!(is_denied(&policy, "rm", &["-f", "/etc/passwd"]));
    assert!(is_denied(&policy, "sh", &["-c", "pg_dump"]));
}

#[test]
fn rclone_remotes_are_defined_only_through_safe_environment_variables() {
    let tmp = tempfile::tempdir().unwrap();
    let policy = toolbox_policy(tmp.path());
    let run = |vars: &[&str]| {
        let mut args: Vec<&str> = vars.to_vec();
        args.extend(["rclone", "lsf", "dest_s3:bucket"]);
        is_denied(&policy, "env", &args)
    };

    assert!(!run(&[
        "RCLONE_CONFIG_DEST_S3_TYPE=s3",
        "RCLONE_CONFIG_DEST_S3_ACCESS_KEY_ID=AKIA",
        "RCLONE_CONFIG_DEST_S3_SECRET_ACCESS_KEY=secret",
    ]));
    assert!(!run(&[
        "RCLONE_CONFIG_SRC_SFTP_TYPE=sftp",
        "RCLONE_CONFIG_SRC_SFTP_KEY_FILE=/k"
    ]));
    assert!(run(&["RCLONE_CONFIG=/etc/shadow"]));
    assert!(run(&["RCLONE_PASSWORD_COMMAND=id"]));
    assert!(run(&["RCLONE_CONFIG_DEST_X_TYPE=local"]));
    assert!(run(&["RCLONE_CONFIG_DEST_X_TYPE=alias"]));
    assert!(run(&["RCLONE_CONFIG_DEST_SFTP_SSH=sh -c id"]));
    assert!(run(&["RCLONE_CONFIG_DEST_SFTP_MD5SUM_COMMAND=id"]));
    assert!(run(&["RCLONE_CONFIG_OTHER_S3_TYPE=s3"]));
}

#[test]
fn openssl_only_inspects_pem_from_stdin() {
    let tmp = tempfile::tempdir().unwrap();
    let policy = toolbox_policy(tmp.path());

    assert!(!is_denied(&policy, "openssl", &["x509", "-noout", "-enddate"]));
    assert!(!is_denied(&policy, "openssl", &["x509", "-pubkey", "-noout"]));
    assert!(!is_denied(&policy, "openssl", &["pkey", "-pubout"]));
    assert!(!is_denied(&policy, "openssl", &["version"]));

    for args in [
        &[][..],
        &["req", "-new"][..],
        &["genrsa"][..],
        &["x509", "-in", "/etc/shadow", "-noout"][..],
        &["x509", "-out", "/etc/cron.d/x"][..],
        &["pkey", "-pubout", "-passin", "pass:x"][..],
        &["x509", "-engine", "evil"][..],
        &["version", "-a"][..],
    ] {
        assert!(is_denied(&policy, "openssl", args), "{args:?}");
    }
}
