//! This host's Ed25519 key. The panel pins its `EndpointId`; the private half never leaves the host.

use agent_proto::SecretKey;
use agent_proto::identity::{IdentityError, load_or_create};
use std::path::{Path, PathBuf};

/// Where a host keeps its key, under its data directory.
pub const KEY_FILE: &str = "identity.key";
/// The `EndpointId` alone, which the panel reads over SSH while it installs the host.
pub const PUBLIC_FILE: &str = "identity.pub";

/// The key in `data_dir`, created on first use, with its public half written beside it.
pub fn load(data_dir: &Path) -> Result<SecretKey, IdentityError> {
    let key = load_or_create(&data_dir.join(KEY_FILE))?;
    let public: PathBuf = data_dir.join(PUBLIC_FILE);
    std::fs::write(&public, format!("{}\n", key.public()))
        .map_err(|source| IdentityError::Io { path: public, source })?;
    Ok(key)
}
