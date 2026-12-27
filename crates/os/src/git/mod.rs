pub use client::GitCli;
pub use remote::{GitRemote, GitRemoteError, GitScheme};
pub use types::{GitBranch, GitStatusEntry};

pub use provider::{GitProvider, GitProviderBuilder};

pub mod client;
pub mod handles;
pub mod provider;
pub mod remote;
pub mod types;
