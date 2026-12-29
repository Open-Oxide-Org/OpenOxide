use std::fmt;
use std::str::FromStr;

/// Strongly-typed memory value. Internally stored as bytes.
///
/// ```
/// use oxos::docker::core::Memory;
///
/// assert_eq!(Memory::mb(512).to_string(), "512m");
/// assert_eq!(Memory::gb(2).to_string(), "2g");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Memory(u64);

impl Memory {
    pub fn bytes(n: u64) -> Self {
        Self(n)
    }
    pub fn kb(n: u64) -> Self {
        Self(n * 1_024)
    }
    pub fn mb(n: u64) -> Self {
        Self(n * 1_024 * 1_024)
    }
    pub fn gb(n: u64) -> Self {
        Self(n * 1_024 * 1_024 * 1_024)
    }
    pub fn as_bytes(self) -> u64 {
        self.0
    }
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const GB: u64 = 1_024 * 1_024 * 1_024;
        const MB: u64 = 1_024 * 1_024;
        const KB: u64 = 1_024;
        if self.0.is_multiple_of(GB) {
            write!(f, "{}g", self.0 / GB)
        } else if self.0.is_multiple_of(MB) {
            write!(f, "{}m", self.0 / MB)
        } else if self.0.is_multiple_of(KB) {
            write!(f, "{}k", self.0 / KB)
        } else {
            write!(f, "{}", self.0)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a memory size such as 512m or 1g")]
pub struct MemoryError;

/// Docker's `--memory` spelling: `512m`, `1g`, `1.5GB` or plain bytes. Zero is refused, as Docker
/// reads it as no limit.
impl FromStr for Memory {
    type Err = MemoryError;

    fn from_str(size: &str) -> Result<Self, Self::Err> {
        let size = size.trim().to_ascii_lowercase();
        let digits = size.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let factor: u64 = match &size[digits.len()..] {
            "" | "b" => 1,
            "k" | "kb" | "ki" | "kib" => 1 << 10,
            "m" | "mb" | "mi" | "mib" => 1 << 20,
            "g" | "gb" | "gi" | "gib" => 1 << 30,
            _ => return Err(MemoryError),
        };
        let bytes = digits.trim().parse::<f64>().map_err(|_| MemoryError)? * factor as f64;
        if !bytes.is_finite() || bytes < 1.0 || bytes >= u64::MAX as f64 {
            return Err(MemoryError);
        }
        Ok(Self(bytes as u64))
    }
}

#[cfg(test)]
#[path = "memory_test.rs"]
mod tests;
