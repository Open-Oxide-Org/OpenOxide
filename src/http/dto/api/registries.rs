use laravel::time::Timestamp;
use serde::Serialize;

use crate::models::Registry;

/// The password is write-only.
#[derive(Serialize)]
pub struct RegistryResource {
    pub id: u64,
    pub name: String,
    pub registry_url: String,
    pub username: String,
    pub server_id: Option<u64>,
    pub last_test_status: Option<String>,
    pub last_tested_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Registry> for RegistryResource {
    fn from(registry: Registry) -> Self {
        Self {
            id: registry.id,
            name: registry.name,
            registry_url: registry.registry_url,
            username: registry.username,
            server_id: registry.server_id,
            last_test_status: registry.last_test_status,
            last_tested_at: registry.last_tested_at,
            created_at: registry.created_at,
            updated_at: registry.updated_at,
        }
    }
}
