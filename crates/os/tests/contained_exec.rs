use std::time::{Duration, Instant};

use oxos::exec::{CommandExecutor, ExecError, LocalExecutor};
use tokio_util::sync::CancellationToken;

/// `timeout` moves its child into a process group of its own, which must not save it.
#[tokio::test]
async fn cancelling_a_contained_command_kills_everything_it_started() {
    let executor = CommandExecutor::Local(LocalExecutor::contained());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    let cancel = CancellationToken::new();
    let script = r#"timeout 30 sh -c 'echo $$ > "$0"; exec sleep 30' "$1""#;
    let args = ["-c", script, "sh", file.to_str().unwrap()];

    let stop = async {
        while std::fs::read_to_string(&file).map_or(true, |pid| !pid.ends_with('\n')) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        cancel.cancel();
    };
    let (result, ()) = tokio::join!(executor.run_cancelled("sh", args, &cancel), stop);
    assert!(matches!(result, Err(ExecError::StreamCancelled)));

    let pid = std::fs::read_to_string(&file).unwrap();
    let stat = format!("/proc/{}/stat", pid.trim());
    let started = Instant::now();
    // A killed process may linger as a zombie until its new parent reaps it.
    while std::fs::read_to_string(&stat).is_ok_and(|stat| !stat.contains(") Z ")) {
        assert!(started.elapsed() < Duration::from_secs(5), "sleep survived");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_contained_command_sees_none_of_the_callers_environment() {
    let executor = CommandExecutor::Local(LocalExecutor::contained());
    let output = executor.run("env", std::iter::empty::<&str>()).await.unwrap();

    assert!(!output.stdout.contains("CARGO"));
    assert!(output.stdout.contains("PATH="));
}
