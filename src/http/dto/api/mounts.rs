use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::http::dto::services::SaveServiceMount;
use crate::models::ServiceMount;

#[laravel::input]
#[validate(authenticated)]
pub struct PatchMount {
    pub mount_type: Sometimes<String>,
    #[validate(required, max_length(500))]
    pub source: Sometimes<String>,
    #[validate(required, max_length(500))]
    pub target: Sometimes<String>,
    pub content: Sometimes<Option<String>>,
    pub read_only: Sometimes<bool>,
}

impl PatchMount {
    /// The whole definition after this patch: what it leaves out keeps the stored value.
    pub fn onto(self, mount: &ServiceMount) -> SaveServiceMount {
        SaveServiceMount {
            mount_type: self.mount_type.present().unwrap_or(&mount.mount_type).clone(),
            source: self.source.present().unwrap_or(&mount.source).clone(),
            target: self.target.present().unwrap_or(&mount.target).clone(),
            content: self.content.present().unwrap_or(&mount.content).clone(),
            read_only: self.read_only.present().copied().unwrap_or(mount.read_only),
        }
    }
}

#[derive(Serialize)]
pub struct MountResource {
    pub id: u64,
    pub service_id: u64,
    pub mount_type: String,
    pub source: String,
    pub target: String,
    /// Config files often hold credentials, so only a token with the `secrets` scope reads them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    pub has_content: bool,
    pub read_only: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl MountResource {
    pub fn new(mount: ServiceMount, secrets: bool) -> Self {
        Self {
            id: mount.id,
            service_id: mount.service_id,
            mount_type: mount.mount_type,
            source: mount.source,
            target: mount.target,
            has_content: mount.content.is_some(),
            content: mount.content.filter(|_| secrets),
            read_only: mount.read_only,
            created_at: mount.created_at,
            updated_at: mount.updated_at,
        }
    }
}
