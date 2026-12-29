//! The machine the running task works on. Every function here panics outside a task.

use os::OsCli;
use os::docker::DockerCli;
use os::exec::CommandExecutor;

use crate::Events;

pub(crate) struct Context {
    executor: CommandExecutor,
    pub(crate) events: Events,
}

tokio::task_local! {
    pub(crate) static CONTEXT: Context;
}

pub(crate) async fn scope<F: Future>(executor: CommandExecutor, events: Events, task: F) -> F::Output {
    CONTEXT.scope(Context { executor, events }, task).await
}

pub fn executor() -> CommandExecutor {
    CONTEXT.with(|context| context.executor.clone())
}

pub fn docker() -> DockerCli {
    os().cli().docker()
}

/// Owns the executor an [`OsCli`] borrows: `ctx::os().cli().disk()`.
pub fn os() -> Os {
    Os(executor())
}

pub struct Os(CommandExecutor);

impl Os {
    pub fn cli(&self) -> OsCli<'_> {
        OsCli::new(&self.0)
    }
}
