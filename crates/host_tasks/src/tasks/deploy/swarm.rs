//! What a single Swarm service needs on a node or a manager before and after its stack is deployed.

use crate::services::deploy::common::ensure_dir;
use crate::services::deploy::swarm::{create_missing, deploy, enable_statements, remove_stack_objects};
use crate::tasks::deploy::common::Secret;
use agent_proto_macros::host_service;
use std::collections::BTreeMap;

use crate::prelude::*;

#[host_service]
impl Deploy {
    /// Creates the bind sources a Swarm service on `server` is missing.
    #[task(PrepareBinds)]
    async fn prepare_binds(sources: Vec<String>, server: String) -> Result<(), String> {
        let os = ctx::os();
        let cli = os.cli();
        let server = &server;
        for source in &sources {
            match cli.file_api().file(source.as_str()).exists().run().await {
                Ok(out) if !out.status.success() => {}
                Err(ExecError::CommandFailed { .. }) => {}
                _ => continue,
            }
            emit::step(format!("Creating the missing bind source {source} on {server}"));
            if let Err(error) = ensure_dir(&cli, source).await {
                emit::step(format!("Warning: {source} could not be created on {server}: {error}"));
            }
        }
        Ok(())
    }

    #[task(EnsureOverlays)]
    async fn ensure_overlays(overlays: Vec<Overlay>) -> Result<(), String> {
        create_missing(&ctx::docker(), &overlays).await
    }

    #[task(DeploySwarmService)]
    async fn deploy_swarm_service(stack: SwarmStack) -> Result<(), String> {
        deploy(&ctx::os().cli(), &stack).await
    }

    #[task(PruneStackObjects)]
    async fn prune_stack_objects(stack: String, keep: Vec<String>) -> Result<(), String> {
        remove_stack_objects(&ctx::docker(), &stack, &keep).await
    }

    #[task(EnableSwarmStatements)]
    async fn enable_swarm_statements(service: String, env: BTreeMap<String, Secret>) -> Result<(), String> {
        let env = env
            .iter()
            .map(|(key, value)| (key.clone(), value.expose().to_string()))
            .collect();
        enable_statements(&ctx::docker(), &service, &env).await;
        Ok(())
    }
}

/// An attachable network is one plain containers may join; the other is encrypted between nodes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    pub name: String,
    pub attachable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StackSecret {
    pub docker_name: String,
    /// The variable it carries.
    pub variable: String,
    pub value: Secret,
}

/// One rendered stack with the Docker objects it refers to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwarmStack {
    pub stack: String,
    pub file: String,
    pub yaml: Secret,
    pub service_id: String,
    /// Docker configs as name and content.
    pub configs: Vec<(String, Secret)>,
    pub secrets: Vec<StackSecret>,
    /// Set for an image no registry knows, so asking one for its digest can only fail or mislead.
    pub local_image: bool,
    /// The manager's name, for the log.
    pub manager: String,
}
