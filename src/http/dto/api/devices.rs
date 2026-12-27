use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::{DevicePlatform, PushDevice, PushProvider};

#[laravel::input]
#[validate(authenticated)]
pub struct RegisterDevice {
    /// Stable per app install, so registering again replaces the row.
    #[validate(required, max_length(100))]
    pub installation_id: String,
    #[validate(required, max_length(80))]
    pub name: String,
    pub platform: DevicePlatform,
    pub provider: PushProvider,
    /// A relay token, or the UnifiedPush or ntfy endpoint.
    #[validate(required, max_length(2048))]
    pub push_token: String,
}

#[derive(Serialize)]
pub struct DeviceResource {
    pub id: u64,
    pub installation_id: String,
    pub name: String,
    pub platform: DevicePlatform,
    pub provider: PushProvider,
    pub last_seen_at: Timestamp,
    pub created_at: Timestamp,
}

impl From<PushDevice> for DeviceResource {
    fn from(device: PushDevice) -> Self {
        Self {
            id: device.id,
            installation_id: device.installation_id,
            name: device.name,
            platform: device.platform,
            provider: device.provider,
            last_seen_at: device.last_seen_at,
            created_at: device.created_at,
        }
    }
}
