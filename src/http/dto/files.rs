use laravel::http::{StatusCode, UploadedFile};
use os::dir::{DirEntry, EntryKind, PinnedError, PinnedFailure};
use serde::Serialize;

use crate::http::dto::errors::ApiError;
use crate::services::server::container_files::ContainerError;
use crate::services::server::file_policy::{PathWarning, RemotePath};
use crate::services::server::files::{FileError, FileView, Listing};

/// Input fields whose value is exact, so `TrimStrings` must leave them alone.
pub const UNTRIMMED: [&str; 5] = ["file_path", "directory_path", "file_name", "new_name", "file_text"];

#[laravel::query]
pub struct FilePathQuery {
    pub file_path: Option<String>,
    /// On a download: show the file in the browser instead of saving it.
    pub inline: Option<bool>,
}

/// Which container of a service, on every container file request; `file_path` where one is read.
#[laravel::query]
pub struct ContainerFileQuery {
    pub file_path: Option<String>,
    /// A compose or stack service. The first one running when absent.
    pub service_name: Option<String>,
    /// A Swarm task. The first one running when absent.
    pub task_id: Option<String>,
    /// As [`FilePathQuery::inline`].
    pub inline: Option<bool>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdateFileContent {
    #[validate(required)]
    pub file_path: String,
    /// `None` empties the file: an empty string arrives as null.
    pub file_text: Option<String>,
    #[validate(required)]
    pub expected_sha256: String,
}

/// A new file or folder.
#[laravel::input]
#[validate(authenticated)]
pub struct StoreEntry {
    #[validate(required)]
    pub directory_path: String,
    #[validate(required)]
    pub file_name: String,
}

#[laravel::input]
#[validate(authenticated)]
pub struct RenameEntry {
    #[validate(required)]
    pub file_path: String,
    #[validate(required)]
    pub new_name: String,
}

#[laravel::input]
#[validate(authenticated)]
pub struct UploadEntry {
    #[validate(required)]
    pub directory_path: String,
    #[validate(required, max_kilobytes(25_600))]
    pub upload: UploadedFile,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileType {
    File,
    Directory,
    Symlink,
    Other,
}

impl From<EntryKind> for FileType {
    fn from(kind: EntryKind) -> Self {
        match kind {
            EntryKind::File => Self::File,
            EntryKind::Directory => Self::Directory,
            EntryKind::Symlink => Self::Symlink,
            EntryKind::Other => Self::Other,
        }
    }
}

#[derive(Serialize)]
pub struct FileEntry {
    pub name: String,
    /// False for a name that is not UTF-8, which can be shown but not acted on.
    pub usable: bool,
    #[serde(rename = "type")]
    pub file_type: FileType,
    pub target_type: Option<FileType>,
    pub link_target: Option<String>,
    pub size: u64,
    pub mode: String,
    pub owner: String,
    pub group: String,
    pub modified: i64,
    pub warning: Option<PathWarning>,
    pub removable: bool,
}

#[derive(Serialize)]
pub struct DirectoryListing {
    pub path: String,
    pub warning: Option<PathWarning>,
    pub writable: bool,
    pub truncated: bool,
    pub entries: Vec<FileEntry>,
}

impl From<Listing> for DirectoryListing {
    fn from(listing: Listing) -> Self {
        let folder = listing.path.as_str().trim_end_matches('/');
        let entry = |entry: DirEntry| {
            let path = RemotePath::parse(&format!("{folder}/{}", entry.name)).ok();
            FileEntry {
                warning: path.as_ref().and_then(RemotePath::warning),
                removable: entry.utf8 && path.is_some_and(|path| path.ensure_removable().is_ok()),
                usable: entry.utf8,
                file_type: entry.kind.into(),
                target_type: entry.target_kind.map(Into::into),
                link_target: entry.link_target,
                size: entry.size,
                mode: format!("{:04o}", entry.mode),
                owner: entry.owner,
                group: entry.group,
                modified: entry.modified,
                name: entry.name,
            }
        };
        let mut entries: Vec<FileEntry> = listing.entries.into_iter().map(entry).collect();
        entries.sort_by_cached_key(|entry| {
            let folder = matches!(entry.file_type, FileType::Directory)
                || matches!(entry.target_type, Some(FileType::Directory));
            (!folder, entry.name.to_lowercase())
        });
        Self {
            warning: listing.path.warning(),
            writable: listing.path.ensure_writable().is_ok(),
            truncated: listing.truncated,
            path: listing.path.as_str().to_owned(),
            entries,
        }
    }
}

#[derive(Serialize)]
pub struct FileContents {
    pub path: String,
    pub size: u64,
    pub mode: String,
    pub modified: i64,
    pub warning: Option<PathWarning>,
    pub binary: bool,
    pub truncated: bool,
    pub text: Option<String>,
    pub sha256: Option<String>,
}

impl From<FileView> for FileContents {
    fn from(view: FileView) -> Self {
        Self {
            path: view.path.as_str().to_owned(),
            size: view.size,
            mode: format!("{:04o}", view.mode),
            modified: view.modified,
            warning: view.warning,
            binary: view.text.is_none(),
            truncated: view.truncated,
            text: view.text,
            sha256: view.sha256,
        }
    }
}

#[derive(Serialize)]
pub struct FileSaved {
    pub sha256: String,
}

#[derive(Serialize)]
pub struct FileChanged {
    pub path: String,
}

pub fn file_error(error: FileError) -> laravel::Error {
    let (status, code) = match &error {
        FileError::Unreachable(_) => (StatusCode::BAD_GATEWAY, "server_unreachable"),
        FileError::Invalid(_) => (StatusCode::UNPROCESSABLE_ENTITY, "invalid_input"),
        FileError::Protected(_) => (StatusCode::FORBIDDEN, "protected_path"),
        FileError::Host(PinnedError::Refused(failure)) => match failure {
            PinnedFailure::Changed => (StatusCode::CONFLICT, "file_changed"),
            PinnedFailure::Exists => (StatusCode::CONFLICT, "exists"),
            PinnedFailure::Missing => (StatusCode::NOT_FOUND, "missing"),
            PinnedFailure::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
            _ => (StatusCode::UNPROCESSABLE_ENTITY, "refused"),
        },
        FileError::Host(_) => (StatusCode::BAD_GATEWAY, "files_failed"),
    };
    ApiError::response(status, code, error.to_string())
}

/// [`file_error`], worded for a container rather than a server.
pub fn container_file_error(error: FileError) -> laravel::Error {
    let (status, code, message) = match error.failure() {
        Some(PinnedFailure::ReadOnly) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "read_only",
            "The container's filesystem is read only here.",
        ),
        Some(PinnedFailure::WriteFailed) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "refused",
            "The container refused to write. Check permissions and free space.",
        ),
        Some(PinnedFailure::Changed) => (
            StatusCode::CONFLICT,
            "file_changed",
            "The file changed in the container since it was opened.",
        ),
        Some(PinnedFailure::Mounted) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "mounted",
            "A volume or file is mounted there, so it cannot be replaced, renamed or deleted from the container.",
        ),
        _ => return file_error(error),
    };
    ApiError::response(status, code, message)
}

pub fn container_error(error: ContainerError) -> laravel::Error {
    let (status, code) = match &error {
        ContainerError::NotRunning | ContainerError::Paused => (StatusCode::CONFLICT, "container_not_running"),
        ContainerError::NoShell => (StatusCode::UNPROCESSABLE_ENTITY, "no_shell"),
        ContainerError::MissingTools => (StatusCode::UNPROCESSABLE_ENTITY, "missing_tools"),
        ContainerError::Unreachable(_) => (StatusCode::BAD_GATEWAY, "server_unreachable"),
    };
    ApiError::response(status, code, error.to_string())
}

/// [`container_error`] for a container that need not belong to a service.
pub fn server_container_error(error: ContainerError) -> laravel::Error {
    match error {
        ContainerError::NotRunning => ApiError::response(
            StatusCode::CONFLICT,
            "container_not_running",
            "The container is not running. Start it to browse its files.",
        ),
        other => container_error(other),
    }
}
