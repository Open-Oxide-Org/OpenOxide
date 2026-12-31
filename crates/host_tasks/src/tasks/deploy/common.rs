//! What more than one area of a deployment uses.

use crate::services::deploy::common::ensure_dir;
use agent_proto_macros::host_service;
use std::fmt;

use crate::prelude::*;

#[host_service]
impl Deploy {
    #[task(PrepareDirectories)]
    async fn prepare_directories(dirs: Vec<String>) -> Result<(), String> {
        let os = ctx::os();
        for dir in &dirs {
            ensure_dir(&os.cli(), dir).await?;
        }
        Ok(())
    }
}

/// A registry password or other value that must not be printed. It travels only inside a task.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

pub const STARTUP_LOG_LINES: usize = 30;

/// The `docker inspect` template that prints a container's healthcheck, or nothing.
pub const HEALTHCHECK_FORMAT: &str = "{{if .Config.Healthcheck}}{{json .Config.Healthcheck}}{{end}}";
