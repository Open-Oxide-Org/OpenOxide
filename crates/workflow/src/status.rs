use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    /// Parked until a delay ends; no worker holds the run meanwhile.
    Waiting,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub const ACTIVE: [Self; 3] = [Self::Queued, Self::Running, Self::Waiting];

    pub fn is_finished(self) -> bool {
        !Self::ACTIVE.contains(&self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Running,
    /// A delay that outlasts the worker.
    Waiting,
    Succeeded,
    Failed,
    Skipped,
}
