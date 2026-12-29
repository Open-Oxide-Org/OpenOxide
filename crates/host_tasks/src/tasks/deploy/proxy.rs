//! The reverse proxy: its route files, its container and its Swarm service.

use crate::services::deploy::proxy::{deploy, stage, write_route};
use crate::tasks::deploy::common::Secret;
use agent_proto_macros::host_service;

use os::docker::core::{Mount, Port};
use os::docker::handles::RestartPolicy;

use crate::prelude::*;

#[host_service]
impl Deploy {
    /// Puts a proxy route file in place, or removes it without `config`. The config may hold password
    /// hashes.
    #[task(WriteProxyRoute)]
    async fn write_proxy_route(dir: String, file: String, config: Option<Secret>) -> Result<(), String> {
        write_route(&ctx::os().cli(), &dir, &file, config.as_ref()).await
    }

    #[task(ReplaceProxyContainer)]
    async fn replace_proxy_container(
        name: String,
        image: String,
        network: String,
        ports: Vec<Port>,
        mounts: Vec<Mount>,
        restart: RestartPolicy,
        extra_network: Option<String>,
    ) -> Result<(), String> {
        crate::services::deploy::proxy::replace_proxy_container(
            name,
            image,
            network,
            ports,
            mounts,
            restart,
            extra_network,
        )
        .await
    }

    #[task(StageProxyFiles)]
    async fn stage_proxy_files(files: ProxyFiles) -> Result<(), String> {
        stage(&files).await
    }

    #[task(DeployProxyService)]
    async fn deploy_proxy_service(proxy: ProxyService) -> Result<(), String> {
        deploy(&proxy).await
    }
}

/// What both proxy runtimes read from the proxy directory.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProxyFiles {
    pub dir: String,
    /// The network the proxy and what it routes to share.
    pub network: String,
    pub config: String,
    /// Written only when there are none yet.
    pub default_middlewares: String,
}

/// The proxy as a Swarm service, taking over from its container.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProxyService {
    pub container: String,
    pub stack: String,
    pub service: String,
    pub file: String,
    pub yaml: String,
}
