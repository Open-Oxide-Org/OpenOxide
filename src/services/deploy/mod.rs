//! What a deployment does on a host; `jobs::deploy_service` decides when it runs.

pub mod archive;
mod compose_health;
mod compose_restore;
pub mod detect;
mod dump;
mod engine;
mod error;
mod execute;
mod health_wait;
pub mod options;
mod patches;
mod plan;
mod query_insights;
mod registry;
mod remove;
mod retry;
mod rollout;
mod secrets;
mod serving;
mod source;
pub mod source_files;
mod stack;
mod stale_network;
mod stream;
mod studio;
pub mod swarm;

pub use compose_health::{ComposeState, compose_state};
pub use dump::DatabaseDump;
pub use engine::sqld_error;
pub use error::{DeployError, is_transient};
pub use health_wait::ready_limit;
pub use options::{
    Healthcheck, LOG_DRIVERS, RESTART_POLICIES, RuntimeOptions, apply_options, is_file_name, is_volume_name,
    parse_labels, parse_networks,
};
pub use patches::{MAX_PATCH_BYTES, MAX_PATCHES, MAX_SERVICE_PATCH_BYTES, PatchPath, PatchSet, PlannedPatch};
pub use plan::{
    ComposePlan, ComposeSource, ContainerPlan, DeployPlan, DropSource, Publish, Released, StackBuild, SwarmPlan,
    SwarmRecord, checkout_dir, compose_error, compose_includes, compose_plan, compose_service_names, container_name,
    data_dir, memory_limit, plan_deploy, stack_build, takes_patches,
};
pub use registry::{RegistryLogin, RegistryPassword};
pub(crate) use remove::remove_stack_objects;
pub use remove::{remove_from_host, retire_from_host};
pub use rollout::{Readiness, readiness};
pub use secrets::{EnvFile, merge_env, named_env_values};
pub use source::{RepositoryAuth, app_auth, clone_auth, repository_aliases, repository_auth};
pub use stack::{replica_lines, restart_stack, service_logs, stack_containers, stack_env, stack_logs, stack_services};
pub use stale_network::is_stale_network_error;
pub use stream::follow_until_idle;
pub use studio::{container_address, studio_container, studio_swarm_service, studio_target, swarm_task_address};

pub(crate) use compose_restore::{Access, abandon_compose};
pub(crate) use execute::{docker_login, execute, execute_swarm, registry_sign_in, released};
pub(crate) use rollout::{Swap, abandon_rollout, abandon_swarm};
pub(crate) use secrets::{generate_password, mask_container_logs, needs_password, secret_values};
pub(crate) use serving::is_serving;
pub(crate) use source::resolve_auth;
pub(crate) use stale_network::{has_stale_network_container, recreate_on_current_network};
