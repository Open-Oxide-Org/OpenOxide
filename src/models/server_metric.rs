use laravel::model::{BelongsTo, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::Server;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// The averaging interval of a metric row. Each tier above 1m is rolled up from the one below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
pub enum Resolution {
    #[serde(rename = "1m")]
    OneMinute,
    #[serde(rename = "10m")]
    TenMinutes,
    #[serde(rename = "20m")]
    TwentyMinutes,
    #[serde(rename = "120m")]
    TwoHours,
    #[serde(rename = "480m")]
    EightHours,
}

impl Resolution {
    /// Ordered so that every source tier comes before the tier built from it.
    pub const ALL: [Self; 5] = [
        Self::OneMinute,
        Self::TenMinutes,
        Self::TwentyMinutes,
        Self::TwoHours,
        Self::EightHours,
    ];

    pub fn period_secs(self) -> u64 {
        match self {
            Self::OneMinute => 60,
            Self::TenMinutes => 600,
            Self::TwentyMinutes => 1200,
            Self::TwoHours => 2 * HOUR,
            Self::EightHours => 8 * HOUR,
        }
    }

    pub fn retention_secs(self) -> u64 {
        match self {
            Self::OneMinute => HOUR,
            Self::TenMinutes => 12 * HOUR,
            Self::TwentyMinutes => DAY,
            Self::TwoHours | Self::EightHours => 7 * DAY,
        }
    }

    /// The tier this one averages, with the fewest of its rows that make an average.
    pub fn source(self) -> Option<(Self, usize)> {
        match self {
            Self::OneMinute => None,
            Self::TenMinutes => Some((Self::OneMinute, 9)),
            Self::TwentyMinutes => Some((Self::TenMinutes, 2)),
            Self::TwoHours => Some((Self::TwentyMinutes, 6)),
            Self::EightHours => Some((Self::TwoHours, 4)),
        }
    }
}

/// The time span a history chart asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
pub enum MetricRange {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "12h")]
    HalfDay,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
}

impl MetricRange {
    pub fn resolution(self) -> Resolution {
        match self {
            Self::Hour => Resolution::OneMinute,
            Self::HalfDay => Resolution::TenMinutes,
            Self::Day => Resolution::TwentyMinutes,
            Self::Week => Resolution::TwoHours,
        }
    }

    pub fn secs(self) -> u64 {
        self.resolution().retention_secs()
    }
}

#[model]
pub struct ServerMetric {
    pub id: u64,
    pub server_id: u64,
    pub cpu_percent: f64,
    pub mem_used: i64,
    pub mem_total: i64,
    pub disk_used: i64,
    pub disk_total: i64,
    pub load1: f64,
    #[default]
    pub net_rx: i64,
    #[default]
    pub net_tx: i64,
    #[default]
    pub containers_running: i32,
    pub recorded_at: Timestamp,
    #[default]
    pub resolution: Resolution,
    #[default]
    pub cpu_max: f64,
    #[default]
    pub mem_used_max: i64,
    /// Bytes per second.
    #[default]
    pub net_rx_rate: f64,
    #[default]
    pub net_tx_rate: f64,

    #[belongs_to]
    pub server: BelongsTo<Server>,
}

/// Usage of one container, keyed by its name on the server. Rates are bytes per second.
#[model]
pub struct ContainerMetric {
    pub id: u64,
    pub server_id: u64,
    pub service_id: Option<u64>,
    pub name: String,
    pub resolution: Resolution,
    pub cpu: f64,
    pub cpu_max: f64,
    pub mem_used: i64,
    pub mem_max: i64,
    pub mem_limit: i64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub block_read_rate: f64,
    pub block_write_rate: f64,
    pub recorded_at: Timestamp,
}
