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
