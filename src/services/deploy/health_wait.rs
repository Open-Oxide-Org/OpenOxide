//! How long to wait for a healthcheck to pass, from the settings Docker runs it with.

use std::time::Duration;

use serde_json::Value;

use crate::config::timeouts::Timeouts;

/// What a container without a slow healthcheck is given.
const DEFAULT_LIMIT: Duration = Duration::from_secs(180);
/// Docker's own values for settings left unset.
const INTERVAL: u64 = 30;
const TIMEOUT: u64 = 30;
const RETRIES: u64 = 3;

/// The `docker inspect` template that prints a container's healthcheck, or nothing.
pub(super) const HEALTHCHECK_FORMAT: &str = "{{if .Config.Healthcheck}}{{json .Config.Healthcheck}}{{end}}";

/// Long enough for the start period and every retry to run, at least three minutes and at most
/// the deployment's own deadline. `healthcheck` is the JSON Docker reports, in nanoseconds.
pub fn ready_limit(healthcheck: &str) -> Duration {
    let Ok(check) = serde_json::from_str::<Value>(healthcheck) else {
        return DEFAULT_LIMIT;
    };
    let seconds = |key: &str, unset: u64| {
        check[key]
            .as_u64()
            .filter(|nanos| *nanos > 0)
            .map_or(unset, |nanos| nanos.div_ceil(1_000_000_000))
    };
    let retries = check["Retries"].as_u64().filter(|n| *n > 0).unwrap_or(RETRIES);
    let attempt = seconds("Interval", INTERVAL).saturating_add(seconds("Timeout", TIMEOUT));
    let needed = seconds("StartPeriod", 0).saturating_add(attempt.saturating_mul(retries.saturating_add(1)));
    let cap = laravel::config().section::<Timeouts>().deploy();
    Duration::from_secs(needed)
        .max(DEFAULT_LIMIT)
        .min(cap.max(DEFAULT_LIMIT))
}
