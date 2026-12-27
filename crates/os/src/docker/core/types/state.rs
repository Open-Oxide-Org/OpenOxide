//! What `docker inspect` says about a container, and what that means for a rollout.

use strum::{Display, EnumString};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Display, EnumString)]
#[strum(serialize_all = "lowercase")]
pub enum ContainerState {
    Created,
    Running,
    Paused,
    Restarting,
    Removing,
    Exited,
    Dead,
}

/// `Absent` is a container without a `HEALTHCHECK`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Display, EnumString)]
#[strum(serialize_all = "lowercase")]
pub enum HealthState {
    #[default]
    #[strum(to_string = "none", serialize = "")]
    Absent,
    Starting,
    Healthy,
    Unhealthy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Healthy,
    /// Up, but with no health check to confirm it.
    Running,
    Starting,
    Failed,
}

impl Readiness {
    pub fn of(state: ContainerState, restarts: u32, health: HealthState) -> Self {
        use ContainerState as State;

        if matches!(state, State::Exited | State::Dead | State::Restarting)
            || restarts > 0
            || health == HealthState::Unhealthy
        {
            return Self::Failed;
        }
        match (state, health) {
            (State::Running, HealthState::Healthy) => Self::Healthy,
            (State::Running, HealthState::Absent) => Self::Running,
            _ => Self::Starting,
        }
    }
}
