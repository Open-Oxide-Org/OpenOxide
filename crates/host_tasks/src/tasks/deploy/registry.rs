//! Signing Docker in to a registry, for the pulls and pushes that follow.

use crate::services::deploy::registry::docker_login;
use crate::tasks::deploy::common::Secret;
use agent_proto_macros::host_service;

use crate::prelude::*;

#[host_service]
impl Deploy {
    #[task(SignInRegistry)]
    async fn sign_in_registry(registry: RegistrySignIn) -> Result<(), String> {
        let registry = &registry;
        docker_login(
            &ctx::docker(),
            &registry.host,
            &registry.username,
            registry.password.expose(),
        )
        .await
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegistrySignIn {
    pub host: String,
    pub username: String,
    pub password: Secret,
}
