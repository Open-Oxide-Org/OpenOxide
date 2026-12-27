use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::models::SshKey;

#[laravel::input]
#[validate(authenticated)]
pub struct PatchSshKey {
    #[validate(required, max_length(120))]
    pub name: Sometimes<String>,
    pub public_key: Option<String>,
    pub private_key: Option<String>,
}

/// The private key is write-only.
#[derive(Serialize)]
pub struct SshKeyResource {
    pub id: u64,
    pub name: String,
    pub public_key: String,
    pub fingerprint: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<SshKey> for SshKeyResource {
    fn from(key: SshKey) -> Self {
        Self {
            id: key.id,
            name: key.name,
            public_key: key.public_key,
            fingerprint: key.fingerprint,
            created_at: key.created_at,
            updated_at: key.updated_at,
        }
    }
}
