use std::time::Duration;

use tokio::sync::mpsc;

use super::line_buffered_script;
use crate::exec::{CommandExecutor, ExecStreamEvent, LocalExecutor};

#[tokio::test]
async fn output_arrives_while_the_script_still_runs() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    // `grep` would hold its line until it exits without `stdbuf`.
    let (program, args) = line_buffered_script("{ echo first; sleep 30; } | grep .");
    let (sender, mut receiver) = mpsc::channel(8);
    let run = executor.run_stream(program, args, sender);
    tokio::pin!(run);

    let event = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::select! {
            event = receiver.recv() => event,
            _ = &mut run => None,
        }
    })
    .await
    .unwrap();

    assert!(matches!(event, Some(ExecStreamEvent::Stdout(bytes)) if bytes == b"first\n"));
}
