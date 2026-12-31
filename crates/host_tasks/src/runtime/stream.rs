//! A streaming command's output, reported line by line while it runs.

use std::collections::VecDeque;
use std::pin::pin;
use std::time::Duration;

use os::exec::{ExecError, ExecExitStatus, ExecResult, ExecStreamEvent};
use os::lines::LineSplitter;
use tokio::sync::mpsc;

use super::emit;

const ERROR_TAIL_LINES: usize = 40;
/// An idle limit that never comes.
const NEVER: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// A failure carries the last lines of output.
pub(crate) async fn follow<Fut>(start: impl FnOnce(mpsc::Sender<ExecStreamEvent>) -> Fut) -> ExecResult<()>
where
    Fut: Future<Output = ExecResult<ExecExitStatus>>,
{
    follow_until_idle(NEVER, start).await
}

/// [`follow`] that gives up, stopping the command, once it has printed nothing for `idle`.
pub(crate) async fn follow_until_idle<Fut>(
    idle: Duration,
    start: impl FnOnce(mpsc::Sender<ExecStreamEvent>) -> Fut,
) -> ExecResult<()>
where
    Fut: Future<Output = ExecResult<ExecExitStatus>>,
{
    let mut quiet = pin!(tokio::time::sleep(idle));
    let (sender, mut events) = mpsc::channel(256);
    let mut run = pin!(start(sender));
    let (mut stdout, mut stderr) = (LineSplitter::new(), LineSplitter::new());
    let mut tail = VecDeque::with_capacity(ERROR_TAIL_LINES);
    let mut status = None;

    loop {
        let lines = tokio::select! {
            result = &mut run, if status.is_none() => {
                status = Some(result);
                continue;
            }
            event = events.recv() => match event {
                Some(ExecStreamEvent::Stdout(bytes)) => stdout.push(&bytes),
                Some(ExecStreamEvent::Stderr(bytes)) => stderr.push(&bytes),
                None => break,
            },
            () = &mut quiet, if status.is_none() => {
                return Err(ExecError::Timeout { seconds: idle.as_secs() });
            }
        };
        quiet.as_mut().reset(tokio::time::Instant::now() + idle);
        for line in lines {
            record(&mut tail, line);
        }
    }
    for line in stdout.finish().into_iter().chain(stderr.finish()) {
        record(&mut tail, line);
    }

    let status = match status {
        Some(status) => status,
        None => run.await,
    }?;
    if status.success() {
        return Ok(());
    }
    Err(ExecError::CommandFailed {
        code: status.code(),
        stderr: tail.into_iter().collect::<Vec<_>>().join("\n"),
    })
}

fn record(tail: &mut VecDeque<String>, line: String) {
    emit::log(line.clone());
    if tail.len() == ERROR_TAIL_LINES {
        tail.pop_front();
    }
    tail.push_back(line);
}
