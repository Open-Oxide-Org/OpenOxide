//! What a refused delete hands the page, so it can offer the forced one.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The session and page prop key.
pub const UNREACHABLE_DELETE: &str = "unreachable_delete";

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeleteTarget {
    Service,
    Project,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct UnreachableDelete {
    pub target: DeleteTarget,
    pub id: u64,
    /// Tells a repeat of the same refusal apart from the one already shown.
    pub at: u64,
}

impl UnreachableDelete {
    pub fn now(target: DeleteTarget, id: u64) -> Self {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
        Self { target, id, at }
    }
}
