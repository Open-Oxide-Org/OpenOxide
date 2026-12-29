//! Multi-step tasks written once: `openoxide-host` runs them on its own machine, and the panel
//! runs the same function over SSH when no agent can.
//!
//! A new task is an `async fn` marked [`host_task`] in `src/tasks/<name>.rs`, or in
//! `src/tasks/<name>/mod.rs` for one that spans several files: its arguments become the request
//! struct named after it, and the build script adds it to [`HostTask`]. Inside it, [`ctx`] reaches
//! the machine and [`emit`] reports; neither follows into a spawned Tokio task.
//!
//! Everything public in a task module is exported from the crate root.

mod runtime;

pub use agent_proto_macros::host_task;
use os::exec::CommandExecutor;
pub use runtime::error::{DeployError, is_transient};
pub use runtime::{ctx, emit, retry};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

/// What a running task says. `Done` or `Error` is always the last one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TaskEvent {
    Step {
        message: String,
    },
    Progress {
        completed: u32,
        total: u32,
    },
    Log {
        text: String,
    },
    /// How much of a container swap would have to be undone if the task stopped here.
    Rollout {
        stage: RolloutStage,
    },
    Done {
        report: Value,
    },
    Error {
        message: String,
    },
}

pub type Events = UnboundedSender<TaskEvent>;

/// A task's request, tied to the report it ends with.
pub trait Task: Into<HostTask> {
    type Report: serde::de::DeserializeOwned;
}

/// Called by the build script's output with every `#[host_task]` under `src/tasks/`.
macro_rules! host_tasks {
    ($($task:ident),* $(,)?) => {
        /// Every task, by the name it travels under.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "task", rename_all = "snake_case")]
        // Built once per dispatch, so a large request costs nothing worth boxing.
        #[allow(clippy::large_enum_variant)]
        pub enum HostTask {
            $($task($task),)*
        }

        $(
            impl From<$task> for HostTask {
                fn from(request: $task) -> Self {
                    Self::$task(request)
                }
            }
        )*

        /// Runs `task` on `executor`, ending the events with its report or its failure.
        pub async fn dispatch(task: HostTask, executor: &CommandExecutor, events: &Events) {
            let work = async move {
                match task {
                    // Boxed: inline, every task's state would be part of every caller's future.
                    $(HostTask::$task(request) => Box::pin(request.run())
                        .await
                        .and_then(|report| serde_json::to_value(report).map_err(|error| error.to_string())),)*
                }
            };
            let result = ctx::scope(executor.clone(), events.clone(), work).await;
            // Nobody listening is not the task's concern: its work is already done.
            let _ = events.send(match result {
                Ok(report) => TaskEvent::Done { report },
                Err(message) => TaskEvent::Error { message },
            });
        }
    };
}

include!(concat!(env!("OUT_DIR"), "/tasks.rs"));
