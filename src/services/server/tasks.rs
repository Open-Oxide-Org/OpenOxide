//! Runs a `host_tasks` task for a server: handed to its agent once, so that the steps run on the
//! host, or else run from here by the same function.

use agent_proto::message::Capability;
use host_tasks::{HostTask, Task, TaskEvent, dispatch};
use os::exec::{CommandExecutor, ExecError, ExecStreamEvent};
use tokio::sync::mpsc;

use crate::config::timeouts::Timeouts;
use crate::models::Server;
use crate::services::server::executor::{Route, ServerExecutor, TASKS_UNSUPPORTED};

/// `on_event` sees each step as it happens; the result is the task's report.
pub async fn run<T: Task>(
    server: &Server,
    task: T,
    mut on_event: impl FnMut(&TaskEvent) + Send,
) -> Result<T::Report, String> {
    let task: HostTask = task.into();
    let executor = ServerExecutor::new(server)?;
    let handed_over = match executor.route() {
        Route::Agent => on_host(&executor, &task, laravel::str::random(32), &mut on_event).await?,
        Route::Ssh => None,
    };
    let report = match handed_over {
        Some(report) => report,
        None => {
            let commands = executor.script_executor().await?;
            from_here(&commands, task, &mut on_event).await?
        }
    };
    serde_json::from_value(report).map_err(|error| format!("Unreadable task report: {error}"))
}

/// For work whose commands the caller has its own executor for. The task is handed over only on a
/// live link, never through the mailbox, which is stored: it may carry secrets. Otherwise it runs
/// here over `commands`.
pub async fn run_over<T: Task>(
    link: Option<&ServerExecutor>,
    commands: &CommandExecutor,
    task: T,
) -> Result<T::Report, String> {
    let task: HostTask = task.into();
    let mut on_event = |_: &TaskEvent| {};
    let handed_over = match link {
        Some(link) if takes_tasks(link).await => on_host(link, &task, laravel::str::random(32), &mut on_event).await?,
        _ => None,
    };
    let report = match handed_over {
        Some(report) => report,
        None => from_here(commands, task, &mut on_event).await?,
    };
    serde_json::from_value(report).map_err(|error| format!("Unreadable task report: {error}"))
}

async fn takes_tasks(link: &ServerExecutor) -> bool {
    link.route() == Route::Agent
        && link
            .agent_client()
            .await
            .is_some_and(|client| client.has(Capability::Script))
}

/// `None` when the host cannot take the task and so has started nothing. Any other failure is
/// final: a host that may have started it must not see it run twice.
pub async fn on_host(
    executor: &ServerExecutor,
    task: &HostTask,
    command_id: String,
    on_event: &mut (impl FnMut(&TaskEvent) + Send),
) -> Result<Option<serde_json::Value>, String> {
    let payload = serde_json::to_string(task).map_err(|error| error.to_string())?;
    let timeout = laravel::config().section::<Timeouts>().deploy_command_secs();
    let (output, mut received) = mpsc::channel(64);
    let sent = executor.run_task(payload, command_id, timeout, output);
    let read = async {
        let mut reader = EventReader::default();
        while let Some(event) = received.recv().await {
            let (ExecStreamEvent::Stdout(bytes) | ExecStreamEvent::Stderr(bytes)) = event;
            reader.read(&bytes, on_event);
        }
        reader.finish(on_event)
    };
    let (sent, (outcome, other)) = tokio::join!(sent, read);

    if let Some(outcome) = outcome {
        return outcome.map(Some);
    }
    let reason = match sent {
        Ok(code) if other.is_empty() => format!("the task ended with exit code {code} and no result"),
        Ok(_) => other,
        Err(ExecError::Agent(reason)) => reason,
        Err(error) => error.to_string(),
    };
    if reason.contains(TASKS_UNSUPPORTED) {
        return Ok(None);
    }
    Err(format!(
        "The agent did not run the task: {reason}. \
         Allow shells on the host (OPENOXIDE_ALLOW_SHELL=1) or set the server's transport to SSH."
    ))
}

/// Runs `task` in this process, its commands sent through `commands`.
pub async fn from_here(
    commands: &CommandExecutor,
    task: HostTask,
    on_event: &mut (impl FnMut(&TaskEvent) + Send),
) -> Result<serde_json::Value, String> {
    let (events, mut received) = mpsc::unbounded_channel();
    let run = async move { dispatch(task, commands, &events).await };
    let read = async {
        let mut outcome = None;
        while let Some(event) = received.recv().await {
            outcome = settled(&event).or(outcome);
            on_event(&event);
        }
        outcome
    };
    let ((), outcome) = tokio::join!(run, read);
    outcome.unwrap_or_else(|| Err("The task ended without a result.".into()))
}

type Outcome = Result<serde_json::Value, String>;

fn settled(event: &TaskEvent) -> Option<Outcome> {
    match event {
        TaskEvent::Done { report } => Some(Ok(report.clone())),
        TaskEvent::Error { message } => Some(Err(message.clone())),
        _ => None,
    }
}

/// Turns a host's output back into events, however it is cut into chunks.
#[derive(Default)]
struct EventReader {
    line: Vec<u8>,
    outcome: Option<Outcome>,
    /// What was not an event: why the command failed, when it did.
    other: String,
}

impl EventReader {
    fn read(&mut self, bytes: &[u8], on_event: &mut impl FnMut(&TaskEvent)) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                self.end_line(on_event);
            }
        }
    }

    fn end_line(&mut self, on_event: &mut impl FnMut(&TaskEvent)) {
        let line = std::mem::take(&mut self.line);
        match serde_json::from_slice::<TaskEvent>(&line) {
            Ok(event) => {
                self.outcome = settled(&event).or(self.outcome.take());
                on_event(&event);
            }
            Err(_) => self.other.push_str(&String::from_utf8_lossy(&line)),
        }
    }

    fn finish(mut self, on_event: &mut impl FnMut(&TaskEvent)) -> (Option<Outcome>, String) {
        if !self.line.is_empty() {
            self.end_line(on_event);
        }
        (self.outcome, self.other.trim().to_string())
    }
}
