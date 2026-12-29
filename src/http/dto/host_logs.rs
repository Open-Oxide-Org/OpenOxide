use laravel::prelude::*;
use os::journal::{JournalPriority, JournalSince};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum LogSource {
    #[default]
    System,
    Kernel,
    Auth,
    Unit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum LogPriority {
    Critical,
    Error,
    Warning,
    Notice,
    Info,
}

impl From<LogPriority> for JournalPriority {
    fn from(priority: LogPriority) -> Self {
        match priority {
            LogPriority::Critical => Self::Critical,
            LogPriority::Error => Self::Error,
            LogPriority::Warning => Self::Warning,
            LogPriority::Notice => Self::Notice,
            LogPriority::Info => Self::Info,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum LogRange {
    QuarterHour,
    Hour,
    SixHours,
    Day,
    Week,
}

impl From<LogRange> for JournalSince {
    fn from(range: LogRange) -> Self {
        match range {
            LogRange::QuarterHour => Self::Minutes(15),
            LogRange::Hour => Self::Hours(1),
            LogRange::SixHours => Self::Hours(6),
            LogRange::Day => Self::Days(1),
            LogRange::Week => Self::Days(7),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum LogPreset {
    OomKills,
}

#[laravel::query]
pub struct HostLogQuery {
    pub source: Option<LogSource>,
    /// Read only with `source=unit`.
    pub unit: Option<String>,
    pub priority: Option<LogPriority>,
    /// Everything kept when absent.
    pub range: Option<LogRange>,
    pub search: Option<String>,
    /// Takes the place of `search`.
    pub preset: Option<LogPreset>,
    pub lines: Option<u32>,
    /// The cursor of the last entry already shown.
    pub after: Option<String>,
    /// The cursor of the oldest entry already shown, to read what came before it.
    pub before: Option<String>,
}
