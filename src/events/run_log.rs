use laravel::event::Event;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunLogSource {
    Schedule,
    Workflow,
}

/// A running command's log has grown. The text stays in the log file; pages fetch it from there.
#[derive(Event)]
#[event(broadcast(name = "run.log", private = "user.{user_id}", immediately))]
pub struct RunLogAppended {
    pub user_id: u64,
    pub source: RunLogSource,
    /// The schedule, or the workflow run.
    pub id: u64,
}
