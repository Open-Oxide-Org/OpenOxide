//! A command that prints without end fails instead of filling this process's memory.

use oxos::exec::{CommandExecutor, ExecError, LocalExecutor, MAX_CAPTURED_BYTES, capture};

#[test]
fn a_capture_past_the_cap_is_refused_rather_than_truncated() {
    let mut buffer = vec![0; MAX_CAPTURED_BYTES - 1];

    assert!(capture(&mut buffer, b"a").is_ok());
    assert!(matches!(
        capture(&mut buffer, b"b"),
        Err(ExecError::OutputTooLarge { .. })
    ));
    assert_eq!(buffer.len(), MAX_CAPTURED_BYTES);
}

#[tokio::test]
async fn a_local_command_over_the_cap_fails() {
    let executor = CommandExecutor::Local(LocalExecutor::contained());
    let size = (MAX_CAPTURED_BYTES + 1).to_string();

    let ran = executor.run("head", ["-c", size.as_str(), "/dev/zero"]).await;

    assert!(ran.is_err_and(|error| error.to_string().contains("exceeded")));
}
