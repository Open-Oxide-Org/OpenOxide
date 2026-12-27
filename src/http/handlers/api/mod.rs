//! Handlers that exist only for `/api/v1`.

pub mod backup_runs;
pub mod backups;
pub mod deployment_logs;
pub mod deployment_rollbacks;
pub mod destinations;
pub mod domains;
pub mod environment_variables;
pub mod environments;
pub mod git_providers;
mod lookup;
pub mod me;
pub mod mounts;
pub mod projects;
pub mod registries;
pub mod server_docker;
pub mod server_setups;
pub mod server_swarm;
pub mod servers;
pub mod service_logs;
pub mod service_restarts;
pub mod service_stops;
pub mod service_variables;
pub mod services;
pub mod ssh_keys;
mod variable_input;
