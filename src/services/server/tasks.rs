//! Runs a `host_tasks` task for a server: handed to its agent once, so that the steps run on the
//! host, or else run from here by the same handler.
//!
//! ```ignore
//! EditFirewall { backend, zone, edit }.on(&server).await?;
//! EditFirewall { backend, zone, edit }.over(Some(&link), executor).await?;
//! ```
//!
//! A request may carry secrets, so it goes only over a live link unless the call says
//! [`Call::allow_mailbox`].

use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::time::Duration;

use agent_proto::message::Capability;
use host_tasks::{Handler, HostTask, TaskEvent, dispatch};
use os::exec::{CommandExecutor, ExecError, ExecStreamEvent};
use tokio::sync::mpsc;

use crate::config::timeouts::Timeouts;
use crate::models::Server;
use crate::services::server::executor::{Delivery, Route, ServerExecutor, TASKS_UNSUPPORTED};

/// Why a task has no report.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum HostCallError {
    /// The server could not be reached at all.
    #[error("{0}")]
    Unreachable(String),
    /// The agent was handed the task and gave no result. It may have started it.
    #[error(
        "The agent did not run the task: {0}. \
         Allow shells on the host (OPENOXIDE_ALLOW_SHELL=1) or set the server's transport to SSH."
    )]
    NotRun(String),
    /// The task itself ended in failure.
    #[error("{0}")]
    Failed(String),
    #[error("Unreadable task report: {0}")]
    Report(String),
    #[error("The task did not finish within {} seconds.", .0.as_secs())]
    TimedOut(Duration),
}

impl From<HostCallError> for String {
    fn from(error: HostCallError) -> Self {
        error.to_string()
    }
}

/// Turns a request into a call: awaiting it gives the task's report.
pub trait HostCall: Handler + Sized {
    /// On `server`, over the transport it is set to.
    fn on(self, server: &Server) -> Call<'_, Self> {
        self.call(Target::Server(server))
    }

    /// For work whose commands the caller has its own executor for: handed to the host over `link`
    /// when that takes tasks, and otherwise run here over `commands`.
    fn over<'a>(self, link: Option<&'a ServerExecutor>, commands: &'a CommandExecutor) -> Call<'a, Self> {
        self.call(Target::Over { link, commands })
    }

    fn call(self, target: Target<'_>) -> Call<'_, Self> {
        Call::new(self, target)
    }
}

impl<T: Handler> HostCall for T {}

/// Where a call goes.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Server(&'a Server),
    Over {
        link: Option<&'a ServerExecutor>,
        commands: &'a CommandExecutor,
    },
}

type OnEvent<'a> = Box<dyn FnMut(&TaskEvent) + Send + 'a>;

#[must_use = "a call does nothing until it is awaited"]
pub struct Call<'a, T> {
    request: T,
    target: Target<'a>,
    on_event: OnEvent<'a>,
    delivery: Delivery,
    command_id: Option<String>,
    timeout: Option<Duration>,
}

impl<'a, T: Handler> Call<'a, T> {
    fn new(request: T, target: Target<'a>) -> Self {
        Self {
            request,
            target,
            on_event: Box::new(|_| {}),
            delivery: Delivery::LinkOnly,
            command_id: None,
            timeout: None,
        }
    }

    /// Sees each event as it happens.
    pub fn on_event(mut self, on_event: impl FnMut(&TaskEvent) + Send + 'a) -> Self {
        self.on_event = Box::new(on_event);
        self
    }

    /// Lets the request go through the mailbox when this process holds no link. The mailbox is
    /// stored, so only for a request without secrets.
    pub fn allow_mailbox(mut self) -> Self {
        self.delivery = Delivery::LinkOrMailbox;
        self
    }

    /// The id the host knows the task by, for a caller that may have to cancel it.
    pub fn command_id(mut self, command_id: impl Into<String>) -> Self {
        self.command_id = Some(command_id.into());
        self
    }

    /// Gives up after `limit`, wherever the task runs.
    pub fn timeout(mut self, limit: Duration) -> Self {
        self.timeout = Some(limit);
        self
    }

    async fn run(self) -> Result<T::Report, HostCallError> {
        let Self {
            request,
            target,
            mut on_event,
            delivery,
            command_id,
            timeout,
        } = self;
        let task: HostTask = request.into();
        let command_id = command_id.unwrap_or_else(|| laravel::str::random(32));
        let work = async {
            match target {
                Target::Server(server) => {
                    let executor = ServerExecutor::new(server).map_err(HostCallError::Unreachable)?;
                    if executor.route() == Route::Agent
                        && let Some(report) =
                            deliver(&executor, &task, command_id, delivery, timeout, &mut on_event).await?
                    {
                        return Ok(report);
                    }
                    let commands = executor.script_executor().await.map_err(HostCallError::Unreachable)?;
                    from_here(&commands, task, &mut on_event).await
                }
                Target::Over { link, commands } => {
                    if let Some(link) = link
                        && (takes_tasks(link).await
                            || (delivery == Delivery::LinkOrMailbox && link.route() == Route::Agent))
                        && let Some(report) = deliver(link, &task, command_id, delivery, timeout, &mut on_event).await?
                    {
                        return Ok(report);
                    }
                    from_here(commands, task, &mut on_event).await
                }
            }
        };
        let report = match timeout {
            Some(limit) => tokio::time::timeout(limit, work)
                .await
                .map_err(|_| HostCallError::TimedOut(limit))??,
            None => work.await?,
        };
        serde_json::from_value(report).map_err(|error| HostCallError::Report(error.to_string()))
    }
}

impl<'a, T> IntoFuture for Call<'a, T>
where
    T: Handler + Send + 'a,
{
    type Output = Result<T::Report, HostCallError>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.run())
    }
}

/// Whether this process holds a live link to a host that runs tasks.
pub async fn takes_tasks(link: &ServerExecutor) -> bool {
    link.route() == Route::Agent
        && link
            .agent_client()
            .await
            .is_some_and(|client| client.has(Capability::Script))
}

/// Hands `task` over a link this process holds, never through the mailbox. `None` when the host
/// cannot take it and so has started nothing. Any other failure is final: a host that may have
/// started it must not see it run twice.
pub async fn on_link(
    executor: &ServerExecutor,
    task: &HostTask,
    command_id: String,
    on_event: &mut (impl FnMut(&TaskEvent) + Send),
) -> Result<Option<serde_json::Value>, HostCallError> {
    deliver(executor, task, command_id, Delivery::LinkOnly, None, on_event).await
}

async fn deliver(
    executor: &ServerExecutor,
    task: &HostTask,
    command_id: String,
    delivery: Delivery,
    limit: Option<Duration>,
    on_event: &mut (impl FnMut(&TaskEvent) + Send),
) -> Result<Option<serde_json::Value>, HostCallError> {
    let payload = serde_json::to_string(task).map_err(|error| HostCallError::NotRun(error.to_string()))?;
    let timeout = match limit {
        Some(limit) => u32::try_from(limit.as_secs()).unwrap_or(u32::MAX).max(1),
        None => laravel::config().section::<Timeouts>().deploy_command_secs(),
    };
    let (output, mut received) = mpsc::channel(64);
    let sent = executor.run_task(payload, command_id, timeout, delivery, output);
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
        return outcome.map(Some).map_err(HostCallError::Failed);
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
    Err(HostCallError::NotRun(reason))
}

/// Runs `task` in this process, its commands sent through `commands`.
pub async fn from_here(
    commands: &CommandExecutor,
    task: HostTask,
    on_event: &mut (impl FnMut(&TaskEvent) + Send),
) -> Result<serde_json::Value, HostCallError> {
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
    outcome
        .unwrap_or_else(|| Err("The task ended without a result.".into()))
        .map_err(HostCallError::Failed)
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
