use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const MAX_TRACKED: usize = 10_000;

/// A fixed window of messages per client address, held in memory.
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    seen: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            seen: Mutex::new(HashMap::new()),
        }
    }

    pub fn allow(&self, client: IpAddr, cost: u32) -> bool {
        let now = Instant::now();
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() >= MAX_TRACKED {
            seen.retain(|_, (since, _)| now.duration_since(*since) < self.window);
        }
        let (since, used) = seen.entry(client).or_insert((now, 0));
        if now.duration_since(*since) >= self.window {
            (*since, *used) = (now, 0);
        }
        let next = used.saturating_add(cost);
        if next > self.limit {
            return false;
        }
        *used = next;

        true
    }
}
