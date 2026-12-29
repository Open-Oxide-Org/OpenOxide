//! Watches disk and memory use. An alert is raised above one level and cleared only below a lower
//! one, so a server hovering around the limit is reported once.

use laravel::cache;
use laravel::time::ToSpan;
use serde::{Deserialize, Serialize};

/// Samples further apart than this do not count as one continuous stretch.
const MAX_GAP_SECONDS: i64 = 5 * 60;
const KEEP_DAYS: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resource {
    Disk,
    Memory,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Threshold {
    /// Percentages of the whole.
    pub raise_above: f64,
    pub clear_below: f64,
    /// How long use must stay above `raise_above` before it is reported.
    pub sustained_seconds: i64,
}

impl Resource {
    pub const fn threshold(self) -> Threshold {
        match self {
            Self::Disk => Threshold {
                raise_above: 90.0,
                clear_below: 85.0,
                sustained_seconds: 0,
            },
            Self::Memory => Threshold {
                raise_above: 95.0,
                clear_below: 85.0,
                sustained_seconds: 5 * 60,
            },
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Disk => "Disk",
            Self::Memory => "Memory",
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Disk => "disk",
            Self::Memory => "memory",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transition {
    Raised,
    Cleared,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    /// When use first went above the limit, while it is not yet reported.
    pub since: Option<i64>,
    pub seen: i64,
    pub alerted: bool,
}

impl Watch {
    /// The state after one reading of `percent` taken at `now` (unix seconds).
    pub fn advance(self, threshold: Threshold, percent: f64, now: i64) -> (Self, Option<Transition>) {
        if self.alerted {
            return if percent < threshold.clear_below {
                (Self::default(), Some(Transition::Cleared))
            } else {
                (self, None)
            };
        }
        if percent <= threshold.raise_above {
            return (Self::default(), None);
        }
        let since = self.since.filter(|_| now - self.seen <= MAX_GAP_SECONDS).unwrap_or(now);
        if now - since >= threshold.sustained_seconds {
            let raised = Self {
                alerted: true,
                ..Self::default()
            };
            return (raised, Some(Transition::Raised));
        }
        let pending = Self {
            since: Some(since),
            seen: now,
            alerted: false,
        };
        (pending, None)
    }
}

/// Applies one reading to the watch held for this server, returning what changed.
pub async fn observe(
    server_id: u64,
    resource: Resource,
    used: u64,
    total: u64,
) -> laravel::Result<Option<(Transition, f64)>> {
    // Some transports report no total when they could not read it, which says nothing either way.
    if total == 0 {
        return Ok(None);
    }
    let percent = used as f64 / total as f64 * 100.0;
    let key = format!("resource-alert:{}:{server_id}", resource.key());
    let watch: Watch = cache::get(&key).await?.unwrap_or_default();
    let (next, transition) = watch.advance(resource.threshold(), percent, laravel::now().timestamp().as_second());
    if next != watch {
        if next == Watch::default() {
            cache::forget(&key).await?;
        } else {
            cache::put(&key, next, KEEP_DAYS.days()).await?;
        }
    }

    Ok(transition.map(|transition| (transition, percent)))
}
