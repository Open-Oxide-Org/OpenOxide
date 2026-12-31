//! The panel ↔ host protocol over `iroh`: framing, typed control messages, Ed25519 identity and
//! the two ends of the connection.

pub mod api;
pub mod client;
pub mod codec;
pub mod identity;
pub mod message;
pub mod rpc;
pub mod status;
pub mod trace;
pub mod transport;
pub mod wire;

pub use client::{AgentClient, Streaming};
pub use status::{Code, Status};

pub use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey};

/// The one ALPN of a connection; each stream then says what it is with an `Open` frame.
pub const ALPN: &[u8] = b"openoxide/agent/1";
pub const PROTOCOL_VERSION: u16 = 1;

/// Binaries `exec`/`ExecTask` may spawn; enforced by the host, not only the panel.
pub const EXEC_ALLOWED_PROGRAMS: [&str; 17] = [
    "docker", "git", "mkdir", "test", "tee", "tar", "unzip", "rm", "env", "nixpacks", "railpack", "pack", "rclone",
    "openssl", "install", "dd", "mv",
];
/// Largest `openoxide-host` an `ApplyUpdate` accepts.
pub const MAX_UPDATE_BYTES: u64 = 128 << 20;
