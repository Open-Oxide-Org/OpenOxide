use laravel::time::Timestamp;
use serde::Serialize;

use crate::http::dto::api_tokens::{TokenUser, TokenWorkspace};
use crate::models::TokenScope;

#[laravel::input]
#[validate(authenticated)]
pub struct StorePairingToken {
    /// What the phone may do; every scope but `secrets` that the issuer holds when absent.
    #[validate(min_items(1), max_items(10))]
    pub scopes: Option<Vec<TokenScope>>,
}

/// Open to anyone: the code is the credential.
#[laravel::input]
#[validate(anyone)]
pub struct ExchangePairingToken {
    #[validate(required, max_length(128))]
    pub code: String,
    #[validate(required, max_length(80))]
    pub device_name: String,
}

#[derive(Serialize)]
pub struct PairingTokenResource {
    pub code: String,
    /// The text to draw as a QR code.
    pub qr_payload: String,
    pub panel_url: String,
    pub scopes: Vec<TokenScope>,
    pub expires_at: Timestamp,
}

#[derive(Serialize)]
pub struct PairedDevice {
    pub token: String,
    pub scopes: Vec<TokenScope>,
    pub expires_at: Option<Timestamp>,
    pub user: TokenUser,
    pub workspace: TokenWorkspace,
}
