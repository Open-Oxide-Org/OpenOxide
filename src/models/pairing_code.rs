use laravel::db::Json;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::models::{DevicePlatform, TokenScope};

/// Where a phone's sign-in stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum PairingStatus {
    /// The code is on screen and nothing has scanned it.
    #[default]
    Waiting,
    /// A phone scanned it and waits for the owner.
    Claimed,
    /// The owner allowed it; the phone has not collected its token.
    Approved,
    Denied,
    Expired,
    /// The token was handed over.
    Consumed,
}

/// A short-lived, single-use code a phone trades for its own API token.
#[model]
pub struct PairingCode {
    pub id: u64,
    pub user_id: u64,
    pub workspace_id: u64,
    pub api_token_id: Option<u64>,
    #[serde(skip)]
    pub code_hash: String,
    pub scopes: Json<Vec<TokenScope>>,
    pub token_expires_at: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub used_at: Option<Timestamp>,
    #[default]
    pub status: PairingStatus,
    pub claim_id: Option<String>,
    #[serde(skip)]
    pub poll_secret_hash: Option<String>,
    pub device_name: Option<String>,
    pub platform: Option<DevicePlatform>,
    pub os_version: Option<String>,
    pub app_version: Option<String>,
    pub ip: Option<String>,
    pub issued_token_id: Option<u64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl PairingCode {
    /// The stored status, or `expired` when a sign-in still in flight has run out of time.
    pub fn current_status(&self) -> PairingStatus {
        let open = matches!(
            self.status,
            PairingStatus::Waiting | PairingStatus::Claimed | PairingStatus::Approved
        );
        if open && self.expires_at <= laravel::now().into() {
            PairingStatus::Expired
        } else {
            self.status
        }
    }
}
