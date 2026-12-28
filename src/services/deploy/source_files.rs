//! A service checkout's committed files, for writing patches against. Reads come from Git, never
//! the working tree, which already holds patches and may hold links that leave it.

use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::git::GitCli;
use os::git::handles::{TreeEntry, TreeListing};

use super::patches::{MAX_PATCH_BYTES, PatchPath};

#[derive(Debug, PartialEq, Eq)]
pub enum SourceError {
    /// No deployment has fetched the repository to this host yet.
    NotCheckedOut,
    /// The file exists in no form a patch could be written against.
    Refused(&'static str),
    Failed(String),
}

#[derive(Debug)]
pub struct SourceFile {
    pub blob: String,
    pub size: u64,
    pub content: String,
}

fn git(executor: &CommandExecutor, checkout: &str) -> GitCli {
    OsCli::new(executor).git().with_repository(checkout)
}

fn failed(error: ExecError) -> SourceError {
    match error {
        ExecError::CommandFailed { stderr, .. }
            if [
                "cannot change to",
                "not a git repository",
                "Not a valid object name HEAD",
            ]
            .iter()
            .any(|missing| stderr.contains(missing)) =>
        {
            SourceError::NotCheckedOut
        }
        error => SourceError::Failed(error.to_string()),
    }
}

/// The files a patch could name.
pub async fn list(executor: &CommandExecutor, checkout: &str) -> Result<TreeListing, SourceError> {
    let mut listing = git(executor, checkout).ls_tree().run().await.map_err(failed)?;
    listing.entries.retain(|entry| PatchPath::parse(&entry.path).is_ok());
    Ok(listing)
}

pub async fn read(executor: &CommandExecutor, checkout: &str, path: &PatchPath) -> Result<SourceFile, SourceError> {
    let git = git(executor, checkout);
    let listing = git.ls_tree().path(path.as_str()).run().await.map_err(failed)?;
    // A folder's path lists what is inside it.
    let Some(TreeEntry { blob, size, .. }) = listing.entries.into_iter().find(|entry| entry.path == path.as_str())
    else {
        return Err(SourceError::Refused(
            "The repository has no regular file at this path. Links and submodules cannot be opened.",
        ));
    };
    if size > MAX_PATCH_BYTES as u64 {
        return Err(SourceError::Refused("This file is larger than 256 KiB."));
    }
    let content = git.cat_file(blob.as_str()).run().await.map_err(failed)?;
    // Replaced bytes change the length, so this also catches text that is not UTF-8.
    if content.len() as u64 != size || content.contains('\0') {
        return Err(SourceError::Refused("Only UTF-8 text files can be opened."));
    }
    Ok(SourceFile { blob, size, content })
}
