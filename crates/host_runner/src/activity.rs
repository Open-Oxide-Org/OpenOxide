//! What the host is in the middle of. Restarting it to update kills every command, so the two
//! never overlap: an update waits for none to run, and none starts while a swap is due.

use agent_proto::Status;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Longer than a swap takes to restart this process. A swap that never happens frees the host
/// after this.
const SWAP_HOLD: Duration = Duration::from_secs(90);

#[derive(Default)]
struct State {
    running: usize,
    swap_until: Option<Instant>,
}

impl State {
    fn swapping(&self) -> bool {
        self.swap_until.is_some_and(|until| Instant::now() < until)
    }
}

#[derive(Default)]
pub struct Activity(Mutex<State>);

/// One running command, counted until dropped.
pub struct Running(Arc<Activity>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.state().running -= 1;
    }
}

impl Activity {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start(self: &Arc<Self>) -> Result<Running, Status> {
        let mut state = self.state();
        if state.swapping() {
            return Err(Status::aborted("the agent is restarting to update; try again shortly"));
        }
        state.running += 1;
        Ok(Running(self.clone()))
    }

    /// Whether an update may go ahead now.
    pub fn check_idle(&self) -> Result<(), Status> {
        idle(&self.state())
    }

    /// Claims the host for a swap, so that nothing starts before the restart.
    pub fn reserve_swap(&self) -> Result<(), Status> {
        let mut state = self.state();
        idle(&state)?;
        state.swap_until = Some(Instant::now() + SWAP_HOLD);
        Ok(())
    }

    /// For a swap that was never scheduled.
    pub fn release_swap(&self) {
        self.state().swap_until = None;
    }
}

fn idle(state: &State) -> Result<(), Status> {
    if state.swapping() {
        return Err(Status::aborted("an update is already running"));
    }
    match state.running {
        0 => Ok(()),
        running => Err(Status::failed_precondition(format!(
            "{running} commands are still running; update once they finish"
        ))),
    }
}
