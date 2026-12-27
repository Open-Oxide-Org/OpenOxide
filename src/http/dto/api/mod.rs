//! The bodies of `/api/v1`. Every response field is picked by hand, so a new model column never
//! reaches a token by accident.

pub mod backups;
pub mod destinations;
pub mod devices;
pub mod domains;
pub mod environments;
pub mod events;
pub mod mounts;
pub mod notifications;
pub mod pairing;
pub mod projects;
pub mod registries;
pub mod server_metrics;
pub mod servers;
pub mod services;
pub mod ssh_keys;
pub mod variables;
