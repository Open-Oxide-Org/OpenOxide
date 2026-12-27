//! Cached looks at a server, served stale while a fresh one is read behind the response. It lives
//! in the shared cache because queue workers change servers too.

use laravel::cache;
use laravel::prelude::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::services::server::inspection::Inspected;

const FRESH_SECONDS: i64 = 30;
const KEPT_MINUTES: i64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Firewall,
    Fail2ban,
    Updates,
    Packages,
    Cleanup,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Firewall => "firewall",
            Self::Fail2ban => "fail2ban",
            Self::Updates => "updates",
            Self::Packages => "packages",
            Self::Cleanup => "cleanup",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot<T> {
    #[serde(flatten)]
    pub inspected: Inspected<T>,
    /// When the host answered, in Unix milliseconds.
    pub measured_at: i64,
    /// Old enough that a newer one is being read; asking again shortly will find it.
    #[serde(default)]
    pub stale: bool,
}

impl<T> Snapshot<T> {
    pub fn map<U>(self, change: impl FnOnce(T) -> U) -> Snapshot<U> {
        Snapshot {
            inspected: match self.inspected {
                Inspected::Ready { report } => Inspected::Ready { report: change(report) },
                Inspected::Unavailable { reason } => Inspected::Unavailable { reason },
            },
            measured_at: self.measured_at,
            stale: self.stale,
        }
    }
}

fn now() -> i64 {
    laravel::now().timestamp().as_millisecond()
}

fn generation_key(server_id: u64) -> String {
    format!("servers.{server_id}.generation")
}

/// Drops everything cached about a server. Call it after anything that may have changed the host.
pub async fn invalidate(server_id: u64) -> laravel::Result<()> {
    // A new key rather than a forget: a read already under way would store what it saw before.
    cache::put(&generation_key(server_id), laravel::str::random(8), 1.days()).await?;
    Ok(())
}

pub async fn cache_key(server_id: u64, kind: Kind) -> laravel::Result<String> {
    let generation: Option<String> = cache::get(&generation_key(server_id)).await?;
    Ok(format!(
        "servers.{server_id}.{}.{}",
        kind.key(),
        generation.unwrap_or_default()
    ))
}

/// The cached look, or a live one when there is none or `refresh` asks for it.
pub async fn read<T, F, Fut>(server_id: u64, kind: Kind, refresh: bool, load: F) -> laravel::Result<Snapshot<T>>
where
    T: Serialize + DeserializeOwned + Send + 'static,
    F: Fn() -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Inspected<T>> + Send + 'static,
{
    let key = cache_key(server_id, kind).await?;
    if refresh {
        cache::forget(&key).await?;
    }
    let look = || {
        let load = load.clone();
        cache::flexible(&key, FRESH_SECONDS.seconds(), KEPT_MINUTES.minutes(), async move || {
            // Boxed: a host inspection's future is big enough to overflow a worker's stack
            // when the framework moves it into the background refresh.
            let inspected = Box::pin(load()).await;
            Ok(Snapshot {
                inspected,
                measured_at: now(),
                stale: false,
            })
        })
    };
    let outdated = |snapshot: &Snapshot<T>| now() - snapshot.measured_at >= FRESH_SECONDS * 1000;

    let mut snapshot: Snapshot<T> = look().await?;
    // An old failure is not worth showing: the host may well answer by now.
    if outdated(&snapshot) && matches!(snapshot.inspected, Inspected::Unavailable { .. }) {
        cache::forget(&key).await?;
        snapshot = look().await?;
    }
    snapshot.stale = outdated(&snapshot);
    Ok(snapshot)
}
