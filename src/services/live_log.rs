//! Copies a running command's output into log files and tells open pages that they grew.

use std::time::Duration;

use os::exec::{ExecError, ExecExitStatus, ExecOutput, ExecResult, ExecStreamEvent, MAX_CAPTURED_BYTES};
use tokio::sync::mpsc;

use crate::config::timeouts::Timeouts;
use crate::events::{RunLogAppended, RunLogSource};
use crate::services::log_files;

/// Output gathered within this long is saved and announced at once.
const BATCH: Duration = Duration::from_millis(200);
/// The most a live log takes; the finished run's log is written by its owner.
const LIVE_BYTES: usize = 200_000;

#[derive(Default)]
pub struct LiveLog {
    pub paths: Vec<String>,
    /// Who to tell, and about what.
    pub notice: Option<(u64, RunLogSource, u64)>,
    /// Put before every line.
    pub indent: &'static str,
}

impl LiveLog {
    /// Runs the command `start` begins and answers as a buffered run would, keeping the logs
    /// current while it lasts.
    pub async fn follow<F>(&self, start: impl FnOnce(mpsc::Sender<ExecStreamEvent>) -> F) -> ExecResult<ExecOutput>
    where
        F: Future<Output = ExecResult<ExecExitStatus>>,
    {
        let (sender, mut receiver) = mpsc::channel(256);
        // A stream has no deadline of its own.
        let seconds = u64::from(laravel::config().section::<Timeouts>().deploy_command_secs());
        let run = tokio::time::timeout(Duration::from_secs(seconds), start(sender));
        let record = async {
            let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
            let (mut pending, mut written, mut line_start) = (Vec::new(), 0, true);
            while let Some(first) = receiver.recv().await {
                let mut next = Some(first);
                while let Some(event) = next {
                    let (kept, bytes) = match event {
                        ExecStreamEvent::Stdout(bytes) => (&mut stdout, bytes),
                        ExecStreamEvent::Stderr(bytes) => (&mut stderr, bytes),
                    };
                    pending.extend_from_slice(&bytes);
                    kept.extend(bytes);
                    // The tail is kept: it is where a command says why it failed.
                    kept.drain(..kept.len().saturating_sub(MAX_CAPTURED_BYTES));
                    next = receiver.try_recv().ok();
                }
                let text = take_text(&mut pending);
                if written < LIVE_BYTES && !text.is_empty() {
                    written += text.len();
                    self.append(&indented(&text, self.indent, &mut line_start)).await;
                    tokio::time::sleep(BATCH).await;
                }
            }
            (stdout, stderr)
        };
        let (status, (stdout, stderr)) = tokio::join!(run, record);
        let mut output = ExecOutput {
            status: ExecExitStatus::Agent(0),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        };
        let code = match status {
            Ok(Ok(status)) if status.success() => {
                output.status = status;
                return Ok(output);
            }
            Ok(Ok(status)) => status.code(),
            Ok(Err(ExecError::CommandFailed { code, .. })) => code,
            Ok(Err(error)) => return Err(interrupted(output, error)),
            Err(_) => return Err(interrupted(output, ExecError::Timeout { seconds })),
        };
        Err(ExecError::CommandFailed {
            code,
            stderr: output.combined_output(),
        })
    }

    pub async fn append(&self, text: &str) {
        if self.paths.is_empty() {
            return;
        }
        for path in &self.paths {
            if let Err(error) = log_files::append(path, text).await {
                tracing::warn!(%error, path, "could not write the live log");
            }
        }
        let Some((user_id, source, id)) = self.notice else {
            return;
        };
        if let Err(error) = (RunLogAppended { user_id, source, id }).dispatch().await {
            tracing::warn!(%error, "could not announce the live log");
        }
    }
}

/// A command that ended without an exit code keeps what it had printed.
fn interrupted(output: ExecOutput, error: ExecError) -> ExecError {
    let printed = output.combined_output();
    if printed.is_empty() {
        return error;
    }
    ExecError::CommandFailed {
        code: None,
        stderr: format!("{printed}\nExecution error: {error}"),
    }
}

/// Takes all of `pending` but a character still missing its last bytes.
fn take_text(pending: &mut Vec<u8>) -> String {
    let end = match std::str::from_utf8(pending) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => pending.len(),
    };
    let taken: Vec<u8> = pending.drain(..end).collect();
    String::from_utf8_lossy(&taken).into_owned()
}

fn indented(text: &str, indent: &str, line_start: &mut bool) -> String {
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive('\n') {
        if *line_start {
            out.push_str(indent);
        }
        out.push_str(part);
        *line_start = part.ends_with('\n');
    }
    out
}

#[cfg(test)]
#[path = "live_log_test.rs"]
mod tests;
