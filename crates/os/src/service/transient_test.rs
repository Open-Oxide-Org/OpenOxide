use super::TransientUnitBuilder;
use crate::exec::{CommandExecutor, LocalExecutor};

#[test]
fn program_and_arguments_follow_the_option_separator() {
    let executor = CommandExecutor::Local(LocalExecutor::new());

    let argv = TransientUnitBuilder::new(&executor, "swap", "/usr/local/bin/tool")
        .args(["--unit=other", "a b"])
        .collect()
        .argv();

    assert_eq!(
        argv,
        [
            "--quiet",
            "--unit=swap",
            "--collect",
            "--",
            "/usr/local/bin/tool",
            "--unit=other",
            "a b"
        ]
    );
}

#[test]
fn a_delayed_unit_is_started_by_a_timer() {
    let executor = CommandExecutor::Local(LocalExecutor::new());

    let argv = TransientUnitBuilder::new(&executor, "rollback", "ufw")
        .args(["disable"])
        .on_active(std::time::Duration::from_secs(60))
        .argv();

    assert_eq!(
        argv,
        ["--quiet", "--unit=rollback", "--on-active=60s", "--", "ufw", "disable"]
    );
}

#[test]
fn a_followed_unit_keeps_its_result_and_writes_a_log() {
    let executor = CommandExecutor::Local(LocalExecutor::new());

    let argv = TransientUnitBuilder::new(&executor, "pkg-1", "apt-get")
        .args(["update"])
        .setenv("DEBIAN_FRONTEND", "noninteractive")
        .remain_after_exit()
        .append_output_to("/var/log/openoxide/pkg-1.log")
        .argv();

    assert_eq!(
        argv,
        [
            "--quiet",
            "--unit=pkg-1",
            "--setenv=DEBIAN_FRONTEND=noninteractive",
            "--remain-after-exit",
            "--property=StandardOutput=append:/var/log/openoxide/pkg-1.log",
            "--property=StandardError=append:/var/log/openoxide/pkg-1.log",
            "--",
            "apt-get",
            "update"
        ]
    );
}
