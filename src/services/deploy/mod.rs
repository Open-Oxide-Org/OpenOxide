//! What a deployment does on a host; `jobs::deploy_service` decides when it runs.

mod application;
pub mod archive;
mod compose_application;
mod compose_restore;
pub mod detect;
mod dump;
mod engine;
mod execute;
mod health_wait;
pub mod options;
mod patches;
mod plan;
mod registry;
mod remove;
mod rollout;
mod rollout_task;
mod secrets;
mod serving;
mod source;
pub mod source_files;
mod stack;
mod stale_network;
mod studio;
pub mod swarm;

pub use dump::DatabaseDump;
pub use engine::sqld_error;
pub use health_wait::ready_limit;
pub use host_tasks::{ComposeState, DeployError, Readiness, compose_state, is_transient, readiness};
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
pub use remove::{remove_from_host, retire_from_host};
pub(crate) use rollout_task::stop_orphaned_task;
pub use rollout_task::{host_task_key, write_events};
pub use secrets::{EnvFile, merge_env, named_env_values};
pub use source::{RepositoryAuth, app_auth, clone_auth, repository_aliases, repository_auth};
pub use stack::{replica_lines, restart_stack, service_logs, stack_containers, stack_env, stack_logs, stack_services};
pub use stale_network::is_stale_network_error;
pub use studio::{container_address, studio_container, studio_swarm_service, studio_target, swarm_task_address};

pub(crate) use application::{ApplicationDeploy, deploy_application};
pub(crate) use compose_application::deploy_compose;
pub(crate) use compose_restore::{Access, abandon_compose};
pub(crate) use execute::{execute, execute_swarm, registry_sign_in, released, signs_in_on_rollout};
pub(crate) use rollout::{Swap, abandon_rollout, abandon_swarm};
pub(crate) use secrets::{generate_password, mask_container_logs, needs_password, secret_values};
pub(crate) use serving::is_serving;
pub(crate) use source::resolve_auth;
pub(crate) use stale_network::{has_stale_network_container, recreate_on_current_network};
