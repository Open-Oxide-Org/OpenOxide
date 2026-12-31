//! What the running task says as it goes. Every function here panics outside a task.

use super::ctx::CONTEXT;
use crate::{ComposeStage, RolloutStage, StoppedWorkload, TaskEvent};

pub fn step(message: impl Into<String>) {
    send(TaskEvent::Step {
        message: message.into(),
    });
}

pub fn progress(completed: u32, total: u32) {
    send(TaskEvent::Progress { completed, total });
}

pub fn log(text: impl Into<String>) {
    send(TaskEvent::Log { text: text.into() });
}

/// A finished command's output as one entry of the log, unless it said nothing.
pub(crate) fn output(text: &str) {
    let text = text.trim_end();
    if !text.is_empty() {
        log(text);
    }
}

/// Yields, so that a caller running this task in process has seen the stage before the change
/// it announces starts.
pub(crate) async fn rollout(stage: RolloutStage) {
    send(TaskEvent::Rollout { stage });
    tokio::task::yield_now().await;
}

/// Yields for the same reason [`rollout`] does.
pub(crate) async fn compose(stage: ComposeStage) {
    send(TaskEvent::Compose { stage });
    tokio::task::yield_now().await;
}

/// Yields for the same reason [`rollout`] does: the caller records this before the stop starts.
pub(crate) async fn stopping(workload: StoppedWorkload) {
    send(TaskEvent::Stopping { workload });
    tokio::task::yield_now().await;
}

fn send(event: TaskEvent) {
    // Nobody listening is not the task's concern.
    CONTEXT.with(|context| {
        let _ = context.events.send(event);
    });
}
