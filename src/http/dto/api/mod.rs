//! The bodies of `/api/v1`. Every response field is picked by hand, so a new model column never
//! reaches a token by accident.

pub mod backups;
pub mod destinations;
pub mod domains;
pub mod environments;
pub mod mounts;
pub mod projects;
pub mod registries;
pub mod servers;
pub mod services;
pub mod ssh_keys;
pub mod variables;
