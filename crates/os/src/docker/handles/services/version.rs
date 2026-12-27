//! Which spec of a service is live, read before a rollout changes it.

use super::ServicesHandle;
use crate::docker::DockerResult;
use crate::docker::error::{DockerObject, is_missing};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceVersion {
    /// Zero when there is no service, or Docker described none.
    pub version: u64,
    pub force_update: u64,
}

impl ServiceVersion {
    pub fn is_new(&self) -> bool {
        self.version == 0
    }
}

impl ServicesHandle<'_> {
    /// `None` only when Docker says there is no service of this name; every other failure is an
    /// error, so a caller never mistakes an unreadable service for an absent one.
    pub async fn version_state(&self, name: &str) -> DockerResult<Option<ServiceVersion>> {
        match self.inspect(name).await {
            Ok(inspect) => Ok(Some(ServiceVersion {
                version: inspect.version.index,
                force_update: inspect.force_update(),
            })),
            Err(error) if is_missing(&error, DockerObject::Service, name) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
