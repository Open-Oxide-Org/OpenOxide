use laravel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::models::MetricRange;
use crate::services::agent::database_metrics::{DatabaseSeries, QueryEntry, QueryStatus};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "lowercase")]
pub enum QueryView {
    Active,
    Top,
}

#[laravel::query]
pub struct DatabaseQueriesQuery {
    pub view: Option<QueryView>,
    #[validate(required, max_length(255))]
    pub container: String,
}

#[derive(Serialize)]
pub struct DatabaseMetricsResponse {
    pub range: MetricRange,
    /// `false` while the server that keeps the history cannot be reached.
    pub available: bool,
    /// `false` when the server has no agent that collects database metrics.
    pub supported: bool,
    pub containers: Vec<DatabaseSeries>,
}

#[derive(Serialize)]
pub struct DatabaseQueriesResponse {
    pub available: bool,
    pub supported: bool,
    pub status: QueryStatus,
    pub notice: String,
    pub entries: Vec<QueryEntry>,
}
