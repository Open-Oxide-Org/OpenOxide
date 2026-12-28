use laravel::time::Timestamp;
use serde::Serialize;

use crate::http::dto::api_tokens::{TokenUser, TokenWorkspace};
use crate::models::{DevicePlatform, PairingCode, PairingStatus, TokenScope};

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

/// Open to anyone: the code is the credential.
#[laravel::input]
#[validate(anyone)]
pub struct ClaimPairingToken {
    #[validate(required, max_length(128))]
    pub code: String,
    #[validate(required, max_length(80))]
    pub device_name: String,
    pub platform: Option<DevicePlatform>,
    #[validate(max_length(40))]
    pub os_version: Option<String>,
    #[validate(max_length(40))]
    pub app_version: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StorePairingApproval {
    /// What the owner left ticked; everything the code offered when absent.
    #[validate(max_items(10))]
    pub scopes: Option<Vec<TokenScope>>,
}

#[derive(Serialize)]
pub struct PairingClaimResource {
    pub claim_id: String,
    pub status: PairingStatus,
    /// Sent back in `X-Poll-Secret`; shown only here.
    pub poll_secret: String,
    pub expires_at: Timestamp,
}

#[derive(Serialize)]
pub struct PairingClaimStatusResource {
    pub status: PairingStatus,
    /// Present on the one `approved` answer that hands the token over.
    #[serde(flatten)]
    pub device: Option<PairedDevice>,
}

/// What the panel polls while the code is on screen.
#[derive(Serialize)]
pub struct PairingStatusResource {
    pub status: PairingStatus,
    pub device_name: Option<String>,
    pub platform: Option<DevicePlatform>,
    pub os_version: Option<String>,
    pub app_version: Option<String>,
    pub ip: Option<String>,
    pub scopes: Vec<TokenScope>,
    pub expires_at: Timestamp,
}

impl From<PairingCode> for PairingStatusResource {
    fn from(pairing: PairingCode) -> Self {
        Self {
            status: pairing.current_status(),
            device_name: pairing.device_name,
            platform: pairing.platform,
            os_version: pairing.os_version,
            app_version: pairing.app_version,
            ip: pairing.ip,
            scopes: pairing.scopes.0,
            expires_at: pairing.expires_at,
        }
    }
}

#[derive(Serialize)]
pub struct PairingTokenResource {
    /// The panel follows the sign-in under this.
    pub id: u64,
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
