//! Retries for steps that change nothing when run twice: inspect, pull, push, login and fetch.
//! Starting, renaming or deploying anything is never retried.

use std::time::Duration;

use backon::{BackoffBuilder, ExponentialBuilder, Retryable};
use os::exec::ExecResult;

use super::error::is_transient;

fn policy() -> ExponentialBuilder {
    ExponentialBuilder::default()
        .with_min_delay(Duration::from_secs(1))
        .with_max_times(2)
}

/// The waits between attempts, for a step that logs as it streams and so loops by hand.
pub(super) fn delays() -> impl Iterator<Item = Duration> {
    policy().build()
}

pub(super) async fn transient<T, F>(step: impl FnMut() -> F) -> ExecResult<T>
where
    F: Future<Output = ExecResult<T>>,
{
    step.retry(policy()).when(is_transient).await
}
