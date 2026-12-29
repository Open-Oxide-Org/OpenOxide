//! The standalone container's part of a deployment: everything between knowing which image to run
//! and it being ready. The panel decides what runs, keeps the records and routes the domains.

use crate::tasks::deploy::registry::RegistrySignIn;
use agent_proto_macros::host_service;
use std::collections::BTreeMap;
use std::fmt;

use os::docker::core::{Cpu, Memory, Mount, Port};
use os::docker::error::is_already_exists;
use os::docker::handles::RestartPolicy;

use crate::prelude::*;

#[host_service]
impl Deploy {
    /// Puts `container` in place of the one running, keeping that one unless the new one comes up.
    #[task(RolloutContainer)]
    async fn rollout_container(
        container: ContainerSpec,
        source: ImageSource,
        registry: Option<RegistrySignIn>,
        proxy_network: String,
        ready_cap_secs: u32,
        restore_secs: u32,
    ) -> Result<(), String> {
        crate::services::deploy::container::rollout_container(
            container,
            source,
            registry,
            proxy_network,
            ready_cap_secs,
            restore_secs,
        )
        .await
    }

    /// Joins a container to `network`, which it may already be on.
    #[task(ConnectNetwork)]
    async fn connect_network(network: String, container: String) -> Result<(), String> {
        match ctx::docker().networks().connect(&network, &container).run().await {
            Ok(_) => Ok(()),
            Err(error) if is_already_exists(&error) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Where the image to run comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum ImageSource {
    /// Built on this machine just before.
    Built,
    Pulled,
    /// A rollback to an image that has to be here already.
    Kept,
    /// A pulled database image, with its data kept in `data_dir`.
    Database {
        data_dir: String,
        postgres: bool,
    },
}

/// `docker run` settings beyond what every container gets.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RuntimeOptions {
    pub ports: Vec<Port>,
    pub mounts: Vec<Mount>,
    /// A volume or bind mount, whose data two containers must not open at once.
    pub stateful: bool,
    /// Host path and content, written before the container starts.
    pub files: Vec<(String, String)>,
    pub restart: Option<RestartPolicy>,
    pub stop_timeout: Option<u32>,
    pub log_driver: Option<String>,
    pub labels: Vec<(String, String)>,
    pub healthcheck: Option<Healthcheck>,
    pub memory_reservation: Option<Memory>,
    pub networks: Vec<String>,
}

// Files, labels and the healthcheck may hold secrets.
impl fmt::Debug for RuntimeOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RuntimeOptions([REDACTED])")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Healthcheck {
    pub command: String,
    pub interval: u32,
    pub timeout: u32,
    pub retries: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Publish {
    /// `None` listens on every interface.
    pub host_ip: Option<String>,
    pub host: u16,
    pub container: u16,
}

/// One container, as the host is told to run it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ContainerSpec {
    pub name: String,
    pub service_id: u64,
    pub image: String,
    pub env: BTreeMap<String, String>,
    /// `None` binds no host port; the container is only reachable over its Docker networks.
    pub publish: Option<Publish>,
    /// The proxy network, for containers domains can route to.
    pub network: Option<String>,
    /// Host directory and the path it is mounted at.
    pub mount: Option<(String, String)>,
    pub entrypoint: Option<String>,
    pub command: Vec<String>,
    pub memory: Option<Memory>,
    pub cpus: Option<Cpu>,
    pub options: RuntimeOptions,
}

// Variables and command arguments hold passwords.
impl fmt::Debug for ContainerSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContainerSpec")
            .field("name", &self.name)
            .field("image", &self.image)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Readiness {
    Healthy,
    /// Up, but with no health check to confirm it.
    Running,
    Starting,
    Failed(String),
}
