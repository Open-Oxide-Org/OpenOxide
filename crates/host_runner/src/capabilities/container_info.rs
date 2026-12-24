//! Restart count and start time come from `GET /containers/{id}/json`, which is asked at most
//! once a minute per container; state and health follow the cheaper container list.

use super::{docker, exec::Policy};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wasm_monitor::docker_stats::{Container, ContainerHealth, Details, Reading};

const REFRESH_EVERY: Duration = Duration::from_secs(60);
/// Entries of removed containers are dropped after this long.
const FORGET_AFTER: Duration = Duration::from_secs(300);

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Inspected {
    restart_count: u64,
    state: InspectedState,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct InspectedState {
    started_at: Option<String>,
    health: Option<InspectedHealth>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InspectedHealth {
    status: String,
}

/// A reading closer than this to the next one says little about CPU use.
const SHORTEST_WINDOW: Duration = Duration::from_millis(500);
/// An older reading would average CPU use over too long to be called current.
const LONGEST_WINDOW: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct InfoCache {
    inspected: Mutex<HashMap<String, (Instant, Inspected)>>,
    readings: Mutex<HashMap<String, (Instant, Reading)>>,
}

impl InfoCache {
    /// What the list says about `container`, completed by its cached inspection. A failed
    /// inspection is retried on the next call.
    pub fn details(
        &self,
        policy: &Policy,
        socket: &str,
        container: &Container,
        deadline: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Details {
        let mut details = container.details();
        let cached = self.entries().get(&container.id).cloned();
        let inspected = match cached {
            Some((at, inspected)) if at.elapsed() < REFRESH_EVERY => Some(inspected),
            stale => match docker::inspect::<Inspected>(policy, socket, container, deadline, cancelled) {
                Ok(inspected) => {
                    let mut entries = self.entries();
                    entries.retain(|_, (at, _)| at.elapsed() < FORGET_AFTER);
                    entries.insert(container.id.clone(), (Instant::now(), inspected.clone()));
                    Some(inspected)
                }
                Err(_) => stale.map(|(_, inspected)| inspected),
            },
        };
        if let Some(inspected) = inspected {
            details.restart_count = Some(inspected.restart_count);
            details.started_at = inspected.state.started_at;
            details.health = details.health.or_else(|| {
                let health = inspected.state.health?;
                ContainerHealth::parse(&health.status)
            });
        }
        details
    }

    /// The last snapshot's reading, to measure CPU use against without waiting.
    pub fn previous_reading(&self, id: &str) -> Option<Reading> {
        let readings = self.readings.lock().unwrap_or_else(|e| e.into_inner());
        readings
            .get(id)
            .filter(|(at, _)| (SHORTEST_WINDOW..LONGEST_WINDOW).contains(&at.elapsed()))
            .map(|(_, reading)| reading.clone())
    }

    pub fn remember_reading(&self, id: &str, reading: Reading) {
        let mut readings = self.readings.lock().unwrap_or_else(|e| e.into_inner());
        readings.retain(|_, (at, _)| at.elapsed() < LONGEST_WINDOW);
        readings.insert(id.to_string(), (Instant::now(), reading));
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, Inspected)>> {
        self.inspected.lock().unwrap_or_else(|e| e.into_inner())
    }
}
