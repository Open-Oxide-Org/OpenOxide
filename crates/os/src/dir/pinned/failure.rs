use crate::exec::ExecError;

/// Why a pinned script stopped, told apart by its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::FromRepr, thiserror::Error)]
#[repr(i32)]
pub enum PinnedFailure {
    #[error("The folder is missing or is reached through a symlink.")]
    NotCanonical = 70,
    #[error("This is not a regular file.")]
    NotAFile = 71,
    #[error("The file changed on the server since it was opened.")]
    Changed = 72,
    #[error("The server refused to write. Check permissions, free space and read-only mounts.")]
    WriteFailed = 73,
    #[error("The server received only part of the data. Nothing was changed.")]
    Incomplete = 74,
    #[error("Something with that name already exists.")]
    Exists = 75,
    #[error("The file or folder no longer exists.")]
    Missing = 76,
    #[error("A filesystem is mounted there. Unmount it first.")]
    Mounted = 77,
    #[error("Browsing files needs GNU find; BusyBox hosts such as Alpine are not supported yet.")]
    Unsupported = 78,
    #[error("The file is larger than the size limit.")]
    TooLarge = 79,
    #[error("The filesystem is read only.")]
    ReadOnly = 80,
}

#[derive(Debug, thiserror::Error)]
pub enum PinnedError {
    #[error(transparent)]
    Refused(#[from] PinnedFailure),
    #[error("The server's answer could not be read.")]
    Garbled,
    #[error(transparent)]
    Exec(ExecError),
}

impl From<ExecError> for PinnedError {
    fn from(error: ExecError) -> Self {
        match error {
            ExecError::CommandFailed { code: Some(code), .. } if PinnedFailure::from_repr(code).is_some() => {
                Self::Refused(PinnedFailure::from_repr(code).expect("checked above"))
            }
            other => Self::Exec(other),
        }
    }
}
