use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::http::dto::servers::ServerListing;
use crate::models::{AgentStatus, MetricRange, ServerStatus};
use crate::services::agent::history::{History, ServerSample};
use crate::services::agent::seconds_ago;

/// The web chart's spans, plus `6h`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
pub enum HistoryRange {
    #[default]
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "6h")]
    SixHours,
    #[serde(rename = "12h")]
    HalfDay,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
}

impl HistoryRange {
    /// The stored span that covers this one.
    pub fn stored(self) -> MetricRange {
        match self {
            Self::Hour => MetricRange::Hour,
            Self::SixHours | Self::HalfDay => MetricRange::HalfDay,
            Self::Day => MetricRange::Day,
            Self::Week => MetricRange::Week,
        }
    }

    /// Set when the stored span is wider than what was asked for.
    fn cutoff(self) -> Option<Timestamp> {
        (self == Self::SixHours).then(|| seconds_ago(6 * 3600))
    }
}

#[laravel::query]
pub struct ServerMetricsQuery {
    pub range: Option<HistoryRange>,
}

/// One charted point. A percentage is null when the server reported no total for it.
#[derive(Serialize)]
pub struct ServerMetricsPoint {
    pub timestamp: Timestamp,
    pub cpu_percent: f64,
    pub cpu_max: f64,
    pub memory_percent: Option<f64>,
    pub mem_used: i64,
    pub mem_total: i64,
    pub disk_percent: Option<f64>,
    pub load1: f64,
    /// Bytes per second.
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
}

impl From<ServerSample> for ServerMetricsPoint {
    fn from(sample: ServerSample) -> Self {
        let percent = |used: i64, total: i64| (total > 0).then_some(used as f64 / total as f64 * 100.0);
        Self {
            timestamp: sample.recorded_at,
            cpu_percent: sample.cpu_percent,
            cpu_max: sample.cpu_max,
            memory_percent: percent(sample.mem_used, sample.mem_total),
            mem_used: sample.mem_used,
            mem_total: sample.mem_total,
            disk_percent: percent(sample.disk_used, sample.disk_total),
            load1: sample.load1,
            net_rx_rate: sample.net_rx_rate,
            net_tx_rate: sample.net_tx_rate,
        }
    }
}

/// A server's newest reading and its history. Every newest figure is null while there is no current sample.
#[derive(Serialize)]
pub struct ServerMetricsResource {
    pub server_id: u64,
    pub status: ServerStatus,
    pub agent_status: AgentStatus,
    pub cpu_percent: Option<f64>,
    pub memory_percent: Option<f64>,
    pub mem_used: Option<i64>,
    pub mem_total: Option<i64>,
    pub disk_percent: Option<f64>,
    /// Bytes per second.
    pub net_rx_rate: Option<f64>,
    pub net_tx_rate: Option<f64>,
    pub sampled_at: Option<Timestamp>,
    pub range: HistoryRange,
    /// Oldest first.
    pub history: Vec<ServerMetricsPoint>,
    /// `false` while the host that keeps the history cannot be asked.
    pub history_available: bool,
}

impl ServerMetricsResource {
    pub fn new(listing: ServerListing, range: HistoryRange, history: History<ServerSample>) -> Self {
        let cutoff = range.cutoff();
        Self {
            server_id: listing.server.id,
            status: listing.server.shown_status(),
            agent_status: listing.server.agent_status,
            cpu_percent: listing.cpu_percent,
            memory_percent: listing.memory_percent,
            mem_used: listing.mem_used,
            mem_total: listing.mem_total,
            disk_percent: listing.disk_percent,
            net_rx_rate: listing.net_rx_rate,
            net_tx_rate: listing.net_tx_rate,
            sampled_at: listing.sampled_at,
            range,
            history: history
                .samples
                .into_iter()
                .filter(|sample| cutoff.is_none_or(|cutoff| sample.recorded_at > cutoff))
                .map(ServerMetricsPoint::from)
                .collect(),
            history_available: history.available,
        }
    }
}
