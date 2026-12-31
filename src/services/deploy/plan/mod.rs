//! Everything a deployment will do on a host, decided before anything runs.

mod app;
mod compose;
mod container;
mod database;
mod source;
mod stack_build;
mod swarm;

use app::uses_image;
use compose::compose_repository;
pub use compose::{ComposePlan, ComposeSource, compose_error, compose_includes, compose_plan, compose_service_names};
use container::command_words;
pub use container::{ContainerPlan, Publish, container_name, memory_limit};
use source::validate_repository;
pub use source::{DropSource, checkout_dir, data_dir, drop_source_dir, takes_patches};
pub use stack_build::{StackBuild, stack_build};
pub use swarm::{SwarmPlan, SwarmRecord};

use super::patches::PatchSet;
use crate::models::{Service, ServiceKind};

/// Everything a deployment will do on the host, decided before anything runs.
#[derive(Debug)]
pub enum DeployPlan {
    App {
        dir: String,
        repo_url: String,
        branch: String,
        submodules: bool,
        /// An uploaded archive, unpacked into `dir` instead of fetching `repo_url`.
        drop: Option<DropSource>,
        /// Where the build starts; its manifest files say which language the service is written in.
        source_dir: String,
        build: builder::Build,
        builder: &'static str,
        /// Settings the chosen builder cannot apply, reported in the deploy log.
        notes: Vec<String>,
        container: Box<ContainerPlan>,
        patches: PatchSet,
    },
    Compose(ComposePlan),
    Image {
        container: Box<ContainerPlan>,
    },
    Database {
        data_dir: String,
        /// Its data mount is settled from the pulled image, see [`with_postgres_data`](super::engine::with_postgres_data).
        postgres: bool,
        container: Box<ContainerPlan>,
    },
    /// A rollback: starts an image already on the server, without fetching or building.
    Release {
        container: Box<ContainerPlan>,
    },
}

/// What a successful deployment ran, kept so it can be run again.
#[derive(Clone, Debug, Default)]
pub struct Released {
    pub image_ref: Option<String>,
    pub compose_snapshot: Option<String>,
    pub commit_sha: Option<String>,
    /// The language or framework found in the source, when this deployment read any.
    pub runtime: Option<String>,
    /// What a Swarm rollout ended as; `None` for standalone deployments.
    pub swarm: Option<SwarmRecord>,
}

impl Released {
    pub fn can_roll_back(&self, kind: ServiceKind) -> bool {
        match kind {
            ServiceKind::App => self.image_ref.is_some(),
            ServiceKind::Compose => self.compose_snapshot.is_some() || self.commit_sha.is_some(),
            ServiceKind::Database => false,
        }
    }
}

impl DeployPlan {
    /// The patch set of a plan that fetches a Git checkout; `None` for every other plan.
    pub fn patches_mut(&mut self) -> Option<&mut PatchSet> {
        match self {
            Self::App {
                drop: None, patches, ..
            } => Some(patches),
            Self::Compose(compose) if matches!(compose.source, ComposeSource::Git { .. }) => Some(&mut compose.patches),
            _ => None,
        }
    }

    pub fn patches(&self) -> Option<&PatchSet> {
        match self {
            Self::App {
                drop: None, patches, ..
            } => Some(patches),
            Self::Compose(compose) if matches!(compose.source, ComposeSource::Git { .. }) => Some(&compose.patches),
            _ => None,
        }
    }

    pub fn container(&self) -> Option<&ContainerPlan> {
        match self {
            Self::App { container, .. }
            | Self::Image { container }
            | Self::Database { container, .. }
            | Self::Release { container } => Some(container),
            Self::Compose(_) => None,
        }
    }

    pub fn swarm(&self) -> Option<&SwarmPlan> {
        self.container().and_then(|container| container.swarm.as_ref())
    }

    pub fn swarm_mut(&mut self) -> Option<&mut SwarmPlan> {
        match self {
            Self::App { container, .. }
            | Self::Image { container }
            | Self::Database { container, .. }
            | Self::Release { container } => container.swarm.as_mut(),
            Self::Compose(_) => None,
        }
    }

    /// This plan, changed to run what `release` ran.
    pub fn rolled_back(self, release: &Released) -> Result<Self, String> {
        let missing = || "The deployment kept nothing this service can roll back to.".to_string();
        match self {
            Self::App { mut container, .. } | Self::Image { mut container } | Self::Release { mut container } => {
                container.image = release.image_ref.clone().ok_or_else(missing)?;
                Ok(Self::Release { container })
            }
            Self::Compose(mut compose) => {
                if let Some(yaml) = &release.compose_snapshot {
                    compose.file = format!("{}/docker-compose.yml", compose.dir);
                    compose.source = ComposeSource::Raw { yaml: yaml.clone() };
                } else {
                    if !matches!(compose.source, ComposeSource::Git { .. }) {
                        return Err(missing());
                    }
                    compose.revision = Some(release.commit_sha.clone().ok_or_else(missing)?);
                }
                Ok(Self::Compose(compose))
            }
            Self::Database { .. } => Err(missing()),
        }
    }
}

pub(super) fn non_blank(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|value| !value.is_empty())
}

pub fn plan_deploy(service: &Service, env_text: &str, deployment_id: u64) -> Result<DeployPlan, String> {
    Ok(match service.kind {
        ServiceKind::App if app::uses_image(service) => app::image_plan(service, env_text)?,
        ServiceKind::App => app::plan(service, env_text, deployment_id)?,
        ServiceKind::Compose => {
            let mut compose = compose_plan(service, env_text)?;
            compose.release = deployment_id;
            if let Some(command) = non_blank(&service.start_command) {
                compose.command = compose::compose_command(command, compose.stack)?;
            }
            DeployPlan::Compose(compose)
        }
        ServiceKind::Database => database::plan(service, env_text)?,
    })
}
