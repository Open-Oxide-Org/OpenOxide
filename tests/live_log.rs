use std::time::Duration;

use app::services::live_log::LiveLog;
use app::services::log_files::{self, LogKind};
use laravel::prelude::*;
use os::exec::live::line_buffered_script;
use os::exec::{CommandExecutor, ExecError, LocalExecutor};

#[laravel::test]
async fn a_line_is_in_the_log_before_the_command_ends(_app: Application) -> laravel::Result<()> {
    let path = LogKind::ScheduleRun.path(1);
    let live = LiveLog {
        paths: vec![path.clone()],
        ..Default::default()
    };
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let run = live.follow(|sender| {
        let (program, args) = line_buffered_script("echo first; sleep 2; echo last; exit 3");
        let executor = &executor;
        async move { executor.run_stream(program, args, sender).await }
    });
    let watch = async {
        for _ in 0..150 {
            if log_files::read(Some(&path)).await == "first\n" {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    };

    let (result, seen) = tokio::join!(run, watch);

    assert!(seen);
    assert!(
        matches!(&result, Err(ExecError::CommandFailed { code: Some(3), stderr }) if stderr == "first\nlast"),
        "{result:?}"
    );
    Ok(())
}
