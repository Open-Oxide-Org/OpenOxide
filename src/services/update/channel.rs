//! Which releases the dashboard offers, chosen in the UI and kept beside the update journal.

use laravel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::update::Update;

pub const STABLE_FEED: &str =
    "https://github.com/Open-Oxide-Org/openoxide/releases/latest/download/openoxide-release.jwt";
/// Lists pre-releases too, which `releases/latest` leaves out.
pub const RELEASES_API: &str = "https://api.github.com/repos/Open-Oxide-Org/openoxide/releases?per_page=10";
pub const MANIFEST_ASSET: &str = "openoxide-release.jwt";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

/// The operator's own feed, which replaces both channels.
pub fn feed_override() -> Option<String> {
    laravel::config()
        .section::<Update>()
        .feed
        .as_deref()
        .map(str::trim)
        .filter(|feed| !feed.is_empty() && *feed != STABLE_FEED)
        .map(str::to_string)
}

/// The channel checks follow; an overridden feed is only ever trusted for stable releases.
pub fn effective_channel() -> UpdateChannel {
    match feed_override() {
        Some(_) => UpdateChannel::Stable,
        None => super::store().channel(),
    }
}
