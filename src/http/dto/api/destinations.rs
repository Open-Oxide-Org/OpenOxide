use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::Destination;

/// The secret access key and the encryption key are write-only.
#[derive(Serialize)]
pub struct DestinationResource {
    pub id: u64,
    pub name: String,
    pub provider: String,
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub access_key: String,
    pub encryption_enabled: bool,
    pub has_encryption_key: bool,
    pub last_test_status: Option<String>,
    pub last_tested_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Destination> for DestinationResource {
    fn from(destination: Destination) -> Self {
        Self {
            has_encryption_key: destination.passphrase().is_some(),
            id: destination.id,
            name: destination.name,
            provider: destination.provider,
            bucket: destination.bucket,
            region: destination.region,
            endpoint: destination.endpoint,
            access_key: destination.access_key,
            encryption_enabled: destination.encryption_enabled,
            last_test_status: destination.last_test_status,
            last_tested_at: destination.last_tested_at,
            created_at: destination.created_at,
            updated_at: destination.updated_at,
        }
    }
}
