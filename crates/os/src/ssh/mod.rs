pub use agent::SshAgentSession;
pub use builder::{SshBuilder, SshCommand, StrictHostKeyChecking, TtyMode};
#[cfg(feature = "ssh")]
pub use generator::{generate_keypair, inspect_keypair};
#[cfg(feature = "ssh")]
pub use russh_client::{
    RusshHandler, RusshSession, RusshTerminal, ServerHostKey, capture_host_key, capture_host_key_fingerprint,
    connect_russh, execute_russh_cmd, execute_russh_cmd_stream,
};
#[cfg(not(feature = "ssh"))]
pub use unsupported::{
    RusshSession, ServerHostKey, capture_host_key, capture_host_key_fingerprint, connect_russh,
    execute_russh_cmd_stream,
};

pub mod agent;
pub mod builder;
#[cfg(feature = "ssh")]
pub mod generator;
#[cfg(feature = "ssh")]
pub mod russh_client;
#[cfg(not(feature = "ssh"))]
mod unsupported;
