use std::fmt;
use std::str::FromStr;

/// Strongly-typed CPU fractional core count.
///
/// ```
/// use oxos::docker::core::Cpu;
///
/// assert_eq!(Cpu::cores(0.5).to_string(), "0.50");
/// assert_eq!(Cpu::milliscores(500).to_string(), "0.50");
/// assert_eq!(Cpu::cores(0.004).to_string(), "0.004");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, serde::Serialize, serde::Deserialize)]
pub struct Cpu(f64);

impl Cpu {
    /// Millicores — e.g. `500` = 0.5 cores.
    pub fn milliscores(m: u32) -> Self {
        Self(m as f64 / 1000.0)
    }
    pub fn cores(m: f64) -> Self {
        Self(m)
    }
    pub fn as_f64(self) -> f64 {
        self.0
    }
}

impl fmt::Display for Cpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Docker counts in nano CPUs; `0` there means no limit, so a positive value never prints as it.
        let cores = if self.0 > 0.0 { self.0.max(NANO) } else { self.0 };
        let exact = format!("{cores:.9}");
        let digits = exact.trim_end_matches('0').len();
        let two_decimals = exact.find('.').map_or(exact.len(), |dot| dot + 3);
        f.write_str(&exact[..digits.max(two_decimals).min(exact.len())])
    }
}

const NANO: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a positive number of CPU cores")]
pub struct CpuError;

impl FromStr for Cpu {
    type Err = CpuError;

    fn from_str(cores: &str) -> Result<Self, Self::Err> {
        cores
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|cores| cores.is_finite() && *cores >= NANO)
            .map(Self)
            .ok_or(CpuError)
    }
}

#[cfg(test)]
#[path = "cpu_test.rs"]
mod tests;
