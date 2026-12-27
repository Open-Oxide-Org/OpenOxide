//! The server file manager: typed pinned-directory builders over the server's script transport.

use os::OsCli;
use os::dir::{DirEntry, EntryKind, PinnedDir, PinnedError, PinnedFailure};
use os::exec::CommandExecutor;
use sha2::{Digest, Sha256};

use super::executor::ServerExecutor;
use super::file_policy::{EntryName, PathWarning, RemotePath};
use crate::models::Server;

pub const MAX_ENTRIES: usize = 2_000;
pub const MAX_EDIT_BYTES: u64 = 512 * 1024;
pub const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_DOWNLOAD_BYTES: u64 = 50 * 1024 * 1024;
/// Under the agent link's 4 MiB message limit, which each chunk travels in.
const UPLOAD_CHUNK: usize = 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Protected(String),
    #[error(transparent)]
    Host(#[from] PinnedError),
}

impl FileError {
    pub fn failure(&self) -> Option<PinnedFailure> {
        match self {
            Self::Host(PinnedError::Refused(failure)) => Some(*failure),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Listing {
    /// The folder actually listed, with symlinks followed.
    pub path: RemotePath,
    pub entries: Vec<DirEntry>,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct FileView {
    pub path: RemotePath,
    pub size: u64,
    pub mode: u32,
    pub modified: i64,
    pub warning: Option<PathWarning>,
    /// Longer than [`MAX_EDIT_BYTES`]; `text` is only the start of it.
    pub truncated: bool,
    /// `None` for a binary file.
    pub text: Option<String>,
    /// Of the whole file; a save must present it.
    pub sha256: Option<String>,
}

/// File content never goes through the mailbox, which would cut and log it, so this needs the
/// agent link to be in this process or SSH.
pub async fn connect(server: &Server) -> Result<CommandExecutor, FileError> {
    ServerExecutor::new(server)
        .map_err(FileError::Unreachable)?
        .direct_script_executor()
        .await
        .map_err(FileError::Unreachable)
}

/// Where the files are: a server, or a container on one.
pub trait FileSystem: Send + Sync {
    fn pinned<'a>(&'a self, directory: &str) -> PinnedDir<'a>;
}

impl FileSystem for CommandExecutor {
    fn pinned<'a>(&'a self, directory: &str) -> PinnedDir<'a> {
        // `dir` takes shell text from its other builders; the pinned ones get the path as an argument.
        OsCli::new(self).dir(directory).pinned()
    }
}

/// The folder holding `path` and the name in it.
fn split(path: &RemotePath) -> Result<(&str, &str), FileError> {
    path.split()
        .ok_or_else(|| FileError::Protected("/ itself cannot be changed.".into()))
}

/// `path` with every symlink followed.
async fn resolve(files: &impl FileSystem, path: &RemotePath) -> Result<(RemotePath, EntryKind), FileError> {
    let relative = format!(".{}", path.as_str());
    let resolved = files.pinned("/").resolve(&relative).await?;
    Ok((RemotePath::parse(&resolved.path)?, resolved.kind))
}

pub async fn list(files: &impl FileSystem, path: &RemotePath) -> Result<Listing, FileError> {
    let (path, listing) = match files.pinned(path.as_str()).list(MAX_ENTRIES).await {
        Err(PinnedError::Refused(PinnedFailure::NotCanonical)) => {
            let (path, _) = resolve(files, path).await?;
            let listing = files.pinned(path.as_str()).list(MAX_ENTRIES).await?;
            (path, listing)
        }
        listing => (path.clone(), listing?),
    };
    Ok(Listing {
        path,
        entries: listing.entries,
        truncated: listing.truncated,
    })
}

pub async fn read(files: &impl FileSystem, path: &RemotePath) -> Result<FileView, FileError> {
    let mut path = path.clone();
    let mut read = {
        let (directory, name) = split(&path)?;
        files.pinned(directory).read(name, MAX_EDIT_BYTES).await
    };
    if matches!(
        read,
        Err(PinnedError::Refused(
            PinnedFailure::NotCanonical | PinnedFailure::NotAFile
        ))
    ) {
        let (target, kind) = resolve(files, &path).await?;
        if kind != EntryKind::File {
            return Err(PinnedError::Refused(PinnedFailure::NotAFile).into());
        }
        path = target;
        let (directory, name) = split(&path)?;
        read = files.pinned(directory).read(name, MAX_EDIT_BYTES).await;
    }
    let content = read?;

    // Kernel files report a size that has nothing to do with what reading them yields.
    let kernel = path.warning() == Some(PathWarning::Kernel);
    if !kernel && content.size > 0 && content.bytes.len() as u64 != content.size.min(MAX_EDIT_BYTES) {
        return Err(FileError::Unreachable(
            "The file arrived incomplete or changed while it was read. Open it again.".into(),
        ));
    }
    let truncated = content.size > MAX_EDIT_BYTES || content.bytes.len() as u64 >= MAX_EDIT_BYTES && kernel;
    let text = decode(content.bytes, truncated);
    let sha256 = (!truncated && !kernel)
        .then(|| text.as_deref().map(|text| sha256(text.as_bytes())))
        .flatten();

    Ok(FileView {
        warning: path.warning(),
        size: content.size,
        mode: content.mode,
        modified: content.modified,
        truncated,
        text,
        sha256,
        path,
    })
}

/// `None` for binary content: a NUL, or bytes that are not UTF-8.
pub fn decode(mut bytes: Vec<u8>, truncated: bool) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    // The cap may fall inside a character.
    if truncated
        && let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
    String::from_utf8(bytes).ok()
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Returns the digest of the saved content, which the next save must present.
pub async fn save(
    files: &impl FileSystem,
    path: &RemotePath,
    expected_sha256: &str,
    text: &str,
) -> Result<String, FileError> {
    path.ensure_writable()?;
    if text.len() as u64 > MAX_EDIT_BYTES {
        return Err(PinnedError::Refused(PinnedFailure::TooLarge).into());
    }
    let (directory, name) = split(path)?;
    files
        .pinned(directory)
        .replace(name, expected_sha256, text.as_bytes())
        .await?;
    Ok(sha256(text.as_bytes()))
}

pub async fn create_file(files: &impl FileSystem, directory: &RemotePath, name: &EntryName) -> Result<(), FileError> {
    directory.join(name).ensure_writable()?;
    Ok(files.pinned(directory.as_str()).create_file(name.as_str()).await?)
}

pub async fn create_directory(
    files: &impl FileSystem,
    directory: &RemotePath,
    name: &EntryName,
) -> Result<(), FileError> {
    directory.join(name).ensure_writable()?;
    Ok(files.pinned(directory.as_str()).create_dir(name.as_str()).await?)
}

pub async fn rename(files: &impl FileSystem, path: &RemotePath, to: &EntryName) -> Result<(), FileError> {
    path.ensure_removable()?;
    let (directory, name) = split(path)?;
    Ok(files.pinned(directory).rename(name, to.as_str()).await?)
}

pub async fn remove(files: &impl FileSystem, path: &RemotePath) -> Result<(), FileError> {
    path.ensure_removable()?;
    let (directory, name) = split(path)?;
    Ok(files.pinned(directory).remove(name).await?)
}

pub async fn download(files: &impl FileSystem, path: &RemotePath) -> Result<Vec<u8>, FileError> {
    download_within(files, path, MAX_DOWNLOAD_BYTES).await
}

/// [`download`], refusing a file over `max` bytes.
pub async fn download_within(files: &impl FileSystem, path: &RemotePath, max: u64) -> Result<Vec<u8>, FileError> {
    let (directory, name) = split(path)?;
    let max = max.min(MAX_DOWNLOAD_BYTES);
    let content = files.pinned(directory).read_whole(name, max).await?;
    if path.warning() != Some(PathWarning::Kernel) && content.bytes.len() as u64 != content.size {
        return Err(FileError::Unreachable(
            "The file arrived incomplete or changed while it was read. Try again.".into(),
        ));
    }
    Ok(content.bytes)
}

/// Creates a new file from `bytes`; it appears under `name` only once it arrived whole.
pub async fn upload(
    files: &impl FileSystem,
    directory: &RemotePath,
    name: &EntryName,
    bytes: &[u8],
) -> Result<(), FileError> {
    directory.join(name).ensure_writable()?;
    if bytes.len() as u64 > MAX_UPLOAD_BYTES {
        return Err(PinnedError::Refused(PinnedFailure::TooLarge).into());
    }
    let folder = files.pinned(directory.as_str());
    let staged = folder.stage(name.as_str()).await?;
    let sent = async {
        for chunk in bytes.chunks(UPLOAD_CHUNK) {
            folder.append(&staged, chunk).await?;
        }
        folder
            .commit(&staged, name.as_str(), bytes.len() as u64, &sha256(bytes))
            .await
    }
    .await;
    if sent.is_err()
        && let Err(error) = folder.discard(&staged).await
    {
        tracing::warn!(%error, "could not remove a partial upload");
    }
    Ok(sent?)
}
