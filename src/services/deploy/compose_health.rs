//! Judges a `docker compose` project from its `ps` output.

use os::docker::ComposeContainer;

#[derive(Debug, PartialEq, Eq)]
pub enum ComposeState {
    Up,
    Starting,
    /// Every container exited cleanly, so nothing is running.
    Finished,
    Failed(String),
}

/// A container that exited cleanly is a finished one-off job, not a failure.
pub fn compose_state(containers: &[ComposeContainer]) -> ComposeState {
    let (mut starting, mut running) = (false, false);
    for container in containers {
        let finished = container.state == "exited" && container.exit_code == 0;
        let broken = matches!(container.state.as_str(), "dead" | "restarting")
            || (container.state == "exited" && !finished)
            || container.health == "unhealthy";
        if broken {
            return ComposeState::Failed(format!(
                "{} is {} (exit code {}, health {:?})",
                container.service, container.state, container.exit_code, container.health
            ));
        }
        running |= !finished;
        starting |= !finished && (container.state != "running" || container.health == "starting");
    }
    match starting {
        true => ComposeState::Starting,
        false if running || containers.is_empty() => ComposeState::Up,
        false => ComposeState::Finished,
    }
}
