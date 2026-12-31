//! Simulates a firewall change and says whether SSH, and the panel's own ports, survive it. The host
//! runs it where the change is made.

pub use host_tasks::firewall_guard::*;
