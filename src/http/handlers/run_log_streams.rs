//! Tells a page the moment a run's log file grows, whichever process writes it. Only the signal is
//! streamed; the page reads the new text from the log's chunk endpoint.

use std::time::Duration;

use axum::extract::Path;
use laravel::auth::Authenticated;
use laravel::http::sse::{Event, EventStream};
use laravel::prelude::*;

use crate::models::{
    Schedule, SchedulePolicy, ScheduleRunRecord, ScheduleStatus, User, Workflow, WorkflowPolicy, WorkflowRun,
    WorkflowRunStatus,
};
use crate::services::log_files::{self, LogKind};
use crate::services::log_watch;

/// The browser reconnects after this, which re-checks that the viewer may still read the log.
const MAX_STREAM: Duration = Duration::from_secs(900);

#[derive(Clone, Copy)]
enum Run {
    Schedule(u64),
    Workflow(u64),
}

impl Run {
    fn log_path(self) -> String {
        match self {
            Self::Schedule(id) => LogKind::ScheduleRun.path(id),
            Self::Workflow(id) => LogKind::WorkflowRun.path(id),
        }
    }

    /// Whether the run is over, and where its log is recorded to be.
    async fn state(self) -> laravel::Result<(bool, String)> {
        let (finished, log_path) = match self {
            Self::Schedule(id) => {
                let run = ScheduleRunRecord::query().find_or_fail(id).await?;
                (!ScheduleStatus::ACTIVE.contains(&run.status), run.log_path)
            }
            Self::Workflow(id) => {
                let run = WorkflowRun::query().find_or_fail(id).await?;
                (!WorkflowRunStatus::ACTIVE.contains(&run.status), run.log_path)
            }
        };
        Ok((finished, log_path.unwrap_or_else(|| self.log_path())))
    }
}

pub async fn schedule_run(
    Authenticated(user): Authenticated<User>,
    Path((schedule_id, run_id)): Path<(u64, u64)>,
) -> laravel::Result<EventStream> {
    let schedule = Schedule::find_or_fail(schedule_id).await?;
    user.authorize(SchedulePolicy::view, &schedule).await?;
    let run = ScheduleRunRecord::query()
        .filter(ScheduleRunRecord::schedule_id.eq(schedule.id))
        .find_or_fail(run_id)
        .await?;

    Ok(follow(Run::Schedule(run.id)))
}

pub async fn workflow_run(Authenticated(user): Authenticated<User>, run: WorkflowRun) -> laravel::Result<EventStream> {
    let workflow = Workflow::find_or_fail(run.workflow_id).await?;
    user.authorize(WorkflowPolicy::view, &workflow).await?;

    Ok(follow(Run::Workflow(run.id)))
}

/// `grown` on connecting and whenever there is more to read, then `done` once the run is over.
fn follow(run: Run) -> EventStream {
    EventStream::channel(async move |sender| {
        let path = run.log_path();
        let deadline = tokio::time::Instant::now() + MAX_STREAM;
        let mut changes = log_watch::changes(&path).await;
        let mut seen = None;

        while tokio::time::Instant::now() < deadline {
            // The status first: a finished run's log is complete by the time it says so.
            let (finished, stored) = run.state().await?;
            let size = log_files::size(&stored).await;
            if seen != Some(size) {
                seen = Some(size);
                sender.send(Event::new("grown", "")).await?;
            }
            if finished {
                sender.send(Event::new("done", "")).await?;
                break;
            }
            changes.wait().await;
        }
        Ok(())
    })
}
