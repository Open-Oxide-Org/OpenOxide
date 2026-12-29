//! How long to wait for a healthcheck to pass, capped at the deployment's own deadline.

use std::time::Duration;

use crate::config::timeouts::Timeouts;

pub fn ready_limit(healthcheck: &str) -> Duration {
    host_tasks::ready_limit(healthcheck, laravel::config().section::<Timeouts>().deploy())
}
