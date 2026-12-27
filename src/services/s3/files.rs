//! A bucket as a file system: keys are paths, and shared prefixes are folders. A folder is real only
//! while some key starts with it, so an empty one is kept by a `name/` marker object.

use laravel::storage::{Disk, NotFound};
use laravel::stream::{StreamExt, TryStreamExt};
use os::dir::{PinnedError, PinnedFailure};

use crate::models::Destination;
use crate::services::server::file_policy::{EntryName, RemotePath};
use crate::services::server::files::{FileError, MAX_EDIT_BYTES, MAX_UPLOAD_BYTES, decode, sha256};

/// Lower than the host's limit: every listed object costs a request for its size.
pub const MAX_ENTRIES: usize = 1_000;
/// A folder is renamed by copying every object in it.
pub const MAX_RENAMED_OBJECTS: usize = 1_000;
const LOOKUPS: usize = 16;

/// An object or folder that may be addressed: the bucket's root is neither.
#[derive(Clone, Debug)]
pub struct ObjectPath {
    path: RemotePath,
    /// Given with a trailing `/`, which picks the folder when an object has the same name.
    folder: bool,
}

impl ObjectPath {
    pub fn parse(path: &str) -> Result<Self, FileError> {
        let folder = path.ends_with('/');
        let path = folder_path(path)?;
        if key(&path).is_empty() {
            return Err(FileError::Protected("The bucket's root cannot be changed.".into()));
        }
        Ok(Self { path, folder })
    }

    pub fn in_folder(directory: &str, name: &str) -> Result<Self, FileError> {
        let name = EntryName::parse(name)?;
        Self::parse(folder_path(directory)?.join(&name).as_str())
    }

    pub fn as_str(&self) -> &str {
        self.path.as_str()
    }

    pub fn sibling(&self, name: &str) -> Result<Self, FileError> {
        let parent = self.path.split().map_or("/", |(parent, _)| parent);
        Self::in_folder(parent, name)
    }

    fn key(&self) -> &str {
        key(&self.path)
    }
}

/// Any folder, the root included.
pub fn folder_path(path: &str) -> Result<RemotePath, FileError> {
    if !addressable(path) {
        return Err(FileError::Invalid(
            "A path cannot contain `\\` or control characters.".into(),
        ));
    }
    RemotePath::parse(path)
}

fn addressable(text: &str) -> bool {
    !text.contains('\\') && !text.chars().any(char::is_control)
}

fn key(path: &RemotePath) -> &str {
    path.as_str().trim_start_matches('/')
}

/// Whether the storage disk would use `key` exactly as written. It drops empty and `.` segments,
/// so acting on any other key would reach a different object.
fn canonical(key: &str) -> bool {
    addressable(key) && key.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub folder: bool,
    /// False for a key that can be shown but not acted on.
    pub usable: bool,
    pub size: u64,
    /// Zero for folders, which have no time of their own.
    pub modified: i64,
}

#[derive(Debug)]
pub struct Listing {
    pub path: RemotePath,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

#[derive(Debug)]
pub struct ObjectView {
    pub path: RemotePath,
    pub size: u64,
    pub modified: i64,
    pub truncated: bool,
    pub text: Option<String>,
    pub sha256: Option<String>,
}

enum Target {
    Object,
    Folder,
}

#[derive(Clone)]
pub struct Bucket {
    disk: Disk,
    destination: Destination,
}

impl Bucket {
    pub fn open(destination: &Destination) -> Result<Self, FileError> {
        let disk = super::disk(&destination.s3()).map_err(|e| FileError::Unreachable(destination.redact(e)))?;
        Ok(Self {
            disk,
            destination: destination.clone(),
        })
    }

    fn failed(&self, error: laravel::Error) -> FileError {
        if error.is::<NotFound>() {
            return refused(PinnedFailure::Missing);
        }
        let error = self.destination.redact(format!("{error:?}"));
        tracing::warn!(destination = self.destination.id, %error, "S3 request failed");
        FileError::Unreachable("The storage could not be reached or refused the request.".into())
    }

    pub async fn list(&self, path: &RemotePath) -> Result<Listing, FileError> {
        let folder = key(path);
        let prefix = if folder.is_empty() {
            String::new()
        } else {
            format!("{folder}/")
        };
        let mut found = Vec::new();
        for (is_folder, mut keys) in [(true, self.disk.directories(folder)), (false, self.disk.files(folder))] {
            while found.len() <= MAX_ENTRIES
                && let Some(key) = keys.try_next().await.map_err(|e| self.failed(e))?
            {
                let name = key.strip_prefix(&prefix).unwrap_or(&key).to_owned();
                if !name.is_empty() {
                    found.push((is_folder, key, name));
                }
            }
        }
        if found.is_empty()
            && !folder.is_empty()
            && !self.disk.directory_exists(folder).await.map_err(|e| self.failed(e))?
        {
            return Err(refused(PinnedFailure::Missing));
        }
        let truncated = found.len() > MAX_ENTRIES;
        found.truncate(MAX_ENTRIES);

        let entries = laravel::stream::iter(found)
            .map(|(folder, key, name)| async move {
                let usable = canonical(&key) && EntryName::parse(&name).is_ok();
                let metadata = match folder || !usable {
                    true => None,
                    // Deleted since it was listed, or unreadable: still worth showing.
                    false => self.disk.metadata(&key).await.ok(),
                };
                Entry {
                    size: metadata.as_ref().map_or(0, |m| m.size),
                    modified: metadata.and_then(|m| m.last_modified).map_or(0, unix),
                    name,
                    folder,
                    usable,
                }
            })
            .buffered(LOOKUPS)
            .collect()
            .await;

        Ok(Listing {
            path: path.clone(),
            entries,
            truncated,
        })
    }

    pub async fn read(&self, path: &ObjectPath) -> Result<ObjectView, FileError> {
        let mut read = self.disk.read_stream(path.key()).await.map_err(|e| self.failed(e))?;
        let size = read.metadata.size;
        let mut bytes = Vec::new();
        while (bytes.len() as u64) < MAX_EDIT_BYTES
            && let Some(chunk) = read.stream.next().await
        {
            bytes.extend_from_slice(&chunk.map_err(|e| self.failed(e))?);
        }
        bytes.truncate(MAX_EDIT_BYTES as usize);
        let truncated = size > MAX_EDIT_BYTES;
        let text = decode(bytes, truncated);

        Ok(ObjectView {
            path: path.path.clone(),
            size,
            modified: read.metadata.last_modified.map_or(0, unix),
            truncated,
            sha256: (!truncated)
                .then(|| text.as_deref().map(|text| sha256(text.as_bytes())))
                .flatten(),
            text,
        })
    }

    /// Replaces an object whose content still has `expected_sha256`. The write is a single `PUT`,
    /// so readers see the old object or the new one; a writer between the check and the `PUT` loses.
    pub async fn save(&self, path: &ObjectPath, expected_sha256: &str, text: String) -> Result<String, FileError> {
        if text.len() as u64 > MAX_EDIT_BYTES {
            return Err(refused(PinnedFailure::TooLarge));
        }
        let current = self.read(path).await?;
        if current.sha256.as_deref() != Some(expected_sha256) {
            return Err(refused(PinnedFailure::Changed));
        }
        let digest = sha256(text.as_bytes());
        self.disk.put(path.key(), text).await.map_err(|e| self.failed(e))?;
        Ok(digest)
    }

    async fn object_exists(&self, key: &str) -> Result<bool, FileError> {
        self.disk.exists(key).await.map_err(|e| self.failed(e))
    }

    async fn folder_exists(&self, key: &str) -> Result<bool, FileError> {
        self.disk.directory_exists(key).await.map_err(|e| self.failed(e))
    }

    async fn ensure_free(&self, path: &ObjectPath) -> Result<(), FileError> {
        if self.object_exists(path.key()).await? || self.folder_exists(path.key()).await? {
            return Err(refused(PinnedFailure::Exists));
        }
        Ok(())
    }

    /// The object of that name, else the folder.
    async fn target(&self, path: &ObjectPath) -> Result<Target, FileError> {
        if !path.folder && self.object_exists(path.key()).await? {
            Ok(Target::Object)
        } else if self.folder_exists(path.key()).await? {
            Ok(Target::Folder)
        } else {
            Err(refused(PinnedFailure::Missing))
        }
    }

    /// Writes a new object; an existing one is never overwritten.
    pub async fn create(&self, path: &ObjectPath, bytes: Vec<u8>) -> Result<(), FileError> {
        if bytes.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(refused(PinnedFailure::TooLarge));
        }
        self.ensure_free(path).await?;
        self.disk.put(path.key(), bytes).await.map_err(|e| self.failed(e))
    }

    pub async fn create_folder(&self, path: &ObjectPath) -> Result<(), FileError> {
        self.ensure_free(path).await?;
        self.disk.make_directory(path.key()).await.map_err(|e| self.failed(e))
    }

    pub async fn remove(&self, path: &ObjectPath) -> Result<(), FileError> {
        match self.target(path).await? {
            Target::Object => self.disk.delete(path.key()).await,
            Target::Folder => self.disk.delete_directory(path.key()).await,
        }
        .map_err(|e| self.failed(e))
    }

    /// Copies, then deletes: S3 has no rename. Nothing is deleted unless every copy succeeded.
    pub async fn rename(&self, from: &ObjectPath, to: &ObjectPath) -> Result<(), FileError> {
        let target = self.target(from).await?;
        self.ensure_free(to).await?;
        match target {
            Target::Object => self
                .disk
                .move_to(from.key(), to.key())
                .await
                .map_err(|e| self.failed(e)),
            Target::Folder => self.rename_folder(from.key(), to.key()).await,
        }
    }

    async fn rename_folder(&self, from: &str, to: &str) -> Result<(), FileError> {
        let files = self.collect(self.disk.all_files(from)).await?;
        let folders = self.collect(self.disk.all_directories(from)).await?;
        let moved = |key: &str| format!("{to}{}", &key[from.len()..]);

        for file in &files {
            self.disk.copy(file, &moved(file)).await.map_err(|e| self.failed(e))?;
        }
        // A folder without a file below it exists only as its marker, which no copy carries over.
        for folder in std::iter::once(from).chain(folders.iter().map(String::as_str)) {
            let below = format!("{folder}/");
            if !files.iter().any(|file| file.starts_with(&below)) {
                self.disk
                    .make_directory(&moved(folder))
                    .await
                    .map_err(|e| self.failed(e))?;
            }
        }
        self.disk.delete_directory(from).await.map_err(|e| self.failed(e))
    }

    async fn collect(&self, mut keys: laravel::storage::EntryStream) -> Result<Vec<String>, FileError> {
        let mut found = Vec::new();
        while let Some(key) = keys.try_next().await.map_err(|e| self.failed(e))? {
            if !canonical(&key) {
                return Err(FileError::Invalid(format!(
                    "This folder holds a key that cannot be copied safely: {key}"
                )));
            }
            if found.len() == MAX_RENAMED_OBJECTS {
                return Err(FileError::Invalid(format!(
                    "A folder with more than {MAX_RENAMED_OBJECTS} objects cannot be renamed here."
                )));
            }
            found.push(key);
        }
        Ok(found)
    }

    pub async fn size(&self, path: &ObjectPath) -> Result<u64, FileError> {
        let metadata = self.disk.metadata(path.key()).await.map_err(|e| self.failed(e))?;
        Ok(metadata.size)
    }

    /// Streamed with `Content-Disposition: inline`, and answers `Range` requests.
    pub fn inline(&self, path: &ObjectPath) -> laravel::Result<laravel::storage::FileResponse> {
        self.disk.response(path.key())
    }

    /// Streamed, so backups of any size can be fetched.
    pub fn download(&self, path: &ObjectPath) -> laravel::Result<laravel::storage::FileResponse> {
        self.disk.download(path.key())
    }
}

fn refused(failure: PinnedFailure) -> FileError {
    PinnedError::Refused(failure).into()
}

fn unix(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}
