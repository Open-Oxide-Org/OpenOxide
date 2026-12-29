use agent_proto::rpc::{ServerMetricPoint, Temperature};
use serde::Serialize;

/// Sizes are bytes, rates bytes per second, the rest percentages or °C.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ServerPressure {
    pub swap_used: u64,
    pub swap_total: u64,
    /// `None` until the host can tell CPU time apart.
    pub iowait: Option<f64>,
    pub steal: Option<f64>,
    pub disk_read_rate: f64,
    pub disk_write_rate: f64,
    pub disk_util: f64,
    pub cores: Vec<f64>,
    pub temperatures: Vec<Temperature>,
}

impl From<ServerMetricPoint> for ServerPressure {
    fn from(point: ServerMetricPoint) -> Self {
        let bytes = |gb: f64| (gb * 1e9) as u64;
        Self {
            swap_used: bytes(point.swap_used_gb),
            swap_total: bytes(point.swap_total_gb),
            iowait: point.cpu_breakdown.map(|cpu| cpu.iowait),
            steal: point.cpu_breakdown.map(|cpu| cpu.steal),
            disk_read_rate: point.disk_read_rate,
            disk_write_rate: point.disk_write_rate,
            disk_util: point.disk_util,
            cores: point.cpu_per_core,
            temperatures: point.temperatures,
        }
    }
}
