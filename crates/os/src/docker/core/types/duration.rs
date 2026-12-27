//! Durations as Docker spells them.

pub const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// Go-style duration compose understands (`1m30s`, `500ms`).
pub fn format_duration(ns: u64) -> String {
    if ns == 0 {
        return "0s".into();
    }
    if ns.is_multiple_of(NANOS_PER_SECOND) {
        let seconds = ns / NANOS_PER_SECOND;
        let (hours, minutes, seconds) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
        let mut out = String::new();
        if hours > 0 {
            out.push_str(&format!("{hours}h"));
        }
        if minutes > 0 {
            out.push_str(&format!("{minutes}m"));
        }
        if seconds > 0 {
            out.push_str(&format!("{seconds}s"));
        }
        return out;
    }
    if ns.is_multiple_of(1_000_000) {
        return format!("{}ms", ns / 1_000_000);
    }
    format!("{ns}ns")
}
