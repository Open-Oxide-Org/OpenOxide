//! Each side keeps one Ed25519 key; its public half is the `EndpointId` the other side pins.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use iroh::SecretKey;

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("{0} is not a 32 byte key; restore it from a backup or delete it and pair again")]
    Corrupt(PathBuf),
    #[error("identity key {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

/// Reads the key at `path`, creating it (mode 0600) on first use. An existing file is never replaced.
pub fn load_or_create(path: &Path) -> Result<SecretKey, IdentityError> {
    let failed = |source| IdentityError::Io {
        path: path.to_path_buf(),
        source,
    };
    match load(path) {
        Err(IdentityError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
        found => return found,
    }
    create(path).map_err(failed)?;
    load(path)
}

fn load(path: &Path) -> Result<SecretKey, IdentityError> {
    let failed = |source| IdentityError::Io {
        path: path.to_path_buf(),
        source,
    };
    let bytes = fs::read(path).map_err(failed)?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| IdentityError::Corrupt(path.to_path_buf()))?;
    fs::set_permissions(path, Permissions::from_mode(0o600)).map_err(failed)?;
    Ok(SecretKey::from_bytes(&bytes))
}

/// Writes beside `path` and links into place, so a crash or a second process never leaves half a key.
fn create(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
    }
    let key = SecretKey::generate();
    let staged = path.with_extension(format!("{}.tmp", key.public().fmt_short()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)?;
    let linked = file
        .write_all(&key.to_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&staged, path));
    fs::remove_file(&staged)?;
    match linked {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}
