//! Whose a Docker object is, and whether the panel refuses to change it.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::http::dto::docker::DockerOwner;
use crate::models::{Server, Service};
use crate::services::agent::types::TRAEFIK_CONTAINER;
use crate::services::server::cleanup;
use crate::services::server::containers::panel_service_id;
use crate::services::swarm::stacks::{PANEL_STACK, TRAEFIK_STACK};

/// The `name:` of the panel's own `compose.yml`.
const PANEL_PROJECT: &str = "openoxide";
const UPDATER_CONTAINER: &str = "openoxide-update";
const COMPOSE_ROOT: &str = "/opt/openoxide/compose/";
const SYSTEM_LOCK: &str = "OpenOxide runs on this container.";
const SWARM_LOCK: &str = "A Swarm service owns this container and would replace it.";

/// The name and labels ownership is read from. A label a container lacks is empty.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Facts {
    pub name: String,
    /// `openoxide.service_id`
    pub service_label: String,
    /// `com.docker.compose.project`
    pub project: String,
    /// `com.docker.compose.project.working_dir`
    pub working_dir: String,
    /// `com.docker.stack.namespace`
    pub stack: String,
    /// `com.docker.swarm.task.id`
    pub swarm_task: String,
}

impl Facts {
    fn is_system(&self) -> bool {
        let name = self.name.as_str();
        name == TRAEFIK_CONTAINER
            || name == UPDATER_CONTAINER
            || self.project == PANEL_PROJECT
            || [TRAEFIK_STACK, PANEL_STACK].contains(&self.stack.as_str())
    }

    /// The service id a label vouches for.
    fn labelled_service(&self) -> Option<u64> {
        let stack_id = |name: &str| name.starts_with("openoxide-svc-").then(|| panel_service_id(name))?;
        self.service_label
            .parse()
            .ok()
            .or_else(|| panel_service_id(self.working_dir.strip_prefix(COMPOSE_ROOT)?.split('/').next()?))
            .or_else(|| stack_id(&self.stack))
            .or_else(|| stack_id(&self.project))
    }

    /// [`labelled_service`](Self::labelled_service), or what the name suggests. A name alone proves
    /// nothing, so it counts only for a service that exists, and never over another compose project.
    fn candidate_service(&self) -> Option<u64> {
        self.labelled_service()
            .or_else(|| self.working_dir.is_empty().then(|| panel_service_id(&self.name))?)
    }
}

/// The services that run on a server or elsewhere in its Swarm.
#[derive(Debug, Default)]
pub struct Ownership {
    services: HashMap<u64, String>,
}

impl Ownership {
    pub async fn load(server: &Server, facts: &[Facts]) -> laravel::Result<Self> {
        let ids: HashSet<u64> = facts.iter().filter_map(Facts::candidate_service).collect();
        if ids.is_empty() {
            return Ok(Self::default());
        }
        let servers: HashSet<u64> = cleanup::cluster_members(server)
            .await?
            .iter()
            .map(|member| member.id)
            .collect();
        let services = Service::query()
            .filter(Service::id.is_in(ids.into_iter().collect::<Vec<_>>()))
            .get()
            .await?
            .into_iter()
            .filter(|service| service.server_id.is_some_and(|id| servers.contains(&id)))
            .map(|service| (service.id, service.name))
            .collect();
        Ok(Self { services })
    }

    pub fn owner(&self, facts: &Facts) -> DockerOwner {
        if facts.is_system() {
            return DockerOwner::System;
        }
        let service = facts
            .candidate_service()
            .and_then(|id| Some((id, self.services.get(&id)?)));
        match service {
            Some((id, name)) => DockerOwner::Service { id, name: name.clone() },
            None if facts.labelled_service().is_some() => DockerOwner::Orphan,
            None => DockerOwner::External,
        }
    }

    /// Why the panel refuses to change a container; `None` when it may, which includes the
    /// containers of services.
    pub fn container_lock(&self, facts: &Facts) -> Option<ContainerLock> {
        match self.owner(facts) {
            DockerOwner::System => Some(ContainerLock::System),
            DockerOwner::Service { .. } => None,
            _ => (!facts.swarm_task.is_empty()).then_some(ContainerLock::SwarmTask),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerLock {
    System,
    SwarmTask,
}

impl ContainerLock {
    pub fn reason(self) -> &'static str {
        match self {
            Self::System => SYSTEM_LOCK,
            Self::SwarmTask => SWARM_LOCK,
        }
    }
}
