use laravel::crypt::Encrypted;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Which self-hosted transport delivers to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum PushProvider {
    OpenoxideRelay,
    UnifiedPush,
    Ntfy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    Ios,
    Android,
}

#[model]
pub struct PushDevice {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: u64,
    pub api_token_id: u64,
    pub installation_id: String,
    pub name: String,
    pub platform: DevicePlatform,
    pub provider: PushProvider,
    /// Whoever holds it can message the phone, so it never leaves the panel.
    #[serde(skip)]
    pub push_token: Encrypted<String>,
    pub last_seen_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
