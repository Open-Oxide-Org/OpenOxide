//! Patchfiles: full-file changes written over a service's checkout after Git and before the build.

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::sync::{Mutex, PoisonError};

use os::OsCli;
use os::exec::{ExecError, ExecOutput, ExecResult};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use super::execute::ensure_dir;
use super::secrets::inline_secrets;
use crate::jobs::deploy_log::DeployLog;
use crate::models::{PatchOperation, ServicePatch};

pub const MAX_PATCH_BYTES: usize = 256 * 1024;
pub const MAX_SERVICE_PATCH_BYTES: usize = 1024 * 1024;
pub const MAX_PATCHES: usize = 50;
const MAX_PATH_BYTES: usize = 255;
const MAX_PATH_DEPTH: usize = 16;

/// A file path inside a checkout. [`PatchPath::parse`] is the only way to make one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PatchPath(String);

impl PatchPath {
    /// Refuses rather than tidies, so what is saved is exactly what is written.
    pub fn parse(path: &str) -> Result<Self, String> {
        let refuse = |why: &str| Err(why.to_string());
        if path.is_empty() {
            return refuse("Enter a file path.");
        }
        if path.len() > MAX_PATH_BYTES {
            return refuse("The path is longer than 255 bytes.");
        }
        if path.starts_with('/') {
            return refuse("Use a path relative to the repository root.");
        }
        if path.contains('\\') || path.chars().any(char::is_control) {
            return refuse("The path cannot contain backslashes or control characters.");
        }
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() > MAX_PATH_DEPTH {
            return refuse("The path is more than 16 folders deep.");
        }
        if parts.iter().any(|part| matches!(*part, "" | "." | "..")) {
            return refuse("The path cannot contain empty, `.` or `..` parts, or end with `/`.");
        }
        if parts.iter().any(|part| part.eq_ignore_ascii_case(".git")) {
            return refuse("Files inside `.git` cannot be patched.");
        }
        Ok(Self(path.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether one path would have to be a folder holding the other.
    pub fn nests_with(&self, other: &Self) -> bool {
        let inside = |outer: &Self, inner: &Self| {
            inner
                .0
                .strip_prefix(outer.0.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        };
        inside(self, other) || inside(other, self)
    }

    /// Every folder above the file, then the file itself.
    fn prefixes(&self) -> impl Iterator<Item = &str> {
        self.0
            .match_indices('/')
            .map(|(end, _)| &self.0[..end])
            .chain([self.0.as_str()])
    }
}

/// One patch as a deployment applies it.
#[derive(Clone)]
pub struct PlannedPatch {
    /// The saved row; `None` for one read back from a deployment's snapshot.
    pub id: Option<u64>,
    pub path: PatchPath,
    pub operation: PatchOperation,
    content: Option<SecretString>,
    pub base_blob: Option<String>,
}

impl fmt::Debug for PlannedPatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlannedPatch")
            .field("path", &self.path)
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct SnapshotEntry {
    operation: PatchOperation,
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
}

impl PlannedPatch {
    pub fn of(row: &ServicePatch) -> Result<Self, String> {
        let content = match row.operation {
            PatchOperation::Delete => None,
            PatchOperation::Create | PatchOperation::Update => Some(SecretString::from(
                row.content.as_ref().map(|content| content.as_str()).unwrap_or_default(),
            )),
        };
        Ok(Self {
            id: Some(row.id),
            path: PatchPath::parse(&row.path)?,
            operation: row.operation,
            content,
            base_blob: row.base_blob.clone(),
        })
    }

    /// The patches as one deployment's record. Only a compose rollback writes files again, so only
    /// it needs `with_content`.
    pub fn snapshot(patches: &[Self], with_content: bool) -> Option<String> {
        if patches.is_empty() {
            return None;
        }
        let entries: Vec<SnapshotEntry> = patches
            .iter()
            .map(|patch| SnapshotEntry {
                operation: patch.operation,
                path: patch.path.as_str().to_string(),
                content: patch
                    .content
                    .as_ref()
                    .filter(|_| with_content)
                    .map(|content| content.expose_secret().to_string()),
            })
            .collect();
        serde_json::to_string(&entries).ok()
    }

    pub fn from_snapshot(snapshot: &str) -> Result<Vec<Self>, String> {
        let unreadable = || "The deployment's saved patches could not be read.".to_string();
        let entries: Vec<SnapshotEntry> = serde_json::from_str(snapshot).map_err(|_| unreadable())?;
        entries
            .into_iter()
            .map(|entry| {
                let content = match entry.operation {
                    PatchOperation::Delete => None,
                    _ => Some(SecretString::from(entry.content.ok_or_else(unreadable)?)),
                };
                Ok(Self {
                    id: None,
                    path: PatchPath::parse(&entry.path)?,
                    operation: entry.operation,
                    content,
                    base_blob: None,
                })
            })
            .collect()
    }

    /// Sensitive `KEY=value` lines, so build output that echoes them is masked.
    pub(crate) fn secrets(&self) -> Vec<String> {
        self.content
            .as_ref()
            .map(|content| inline_secrets(content.expose_secret()).collect())
            .unwrap_or_default()
    }
}

/// What a deployment applies, and what earlier ones left in the checkout.
#[derive(Debug, Default)]
pub struct PatchSet {
    pub apply: Vec<PlannedPatch>,
    /// Files an earlier deployment wrote, removed before the next checkout.
    pub written_before: Vec<PatchPath>,
    /// Repository blobs found under patches that had none recorded.
    seen: Mutex<Vec<(u64, String)>>,
}

impl PatchSet {
    pub fn new(apply: Vec<PlannedPatch>, written_before: Vec<PatchPath>) -> Self {
        Self {
            apply,
            written_before,
            seen: Mutex::default(),
        }
    }

    /// The files this deployment writes.
    pub fn writes(&self) -> BTreeSet<PatchPath> {
        self.apply
            .iter()
            .filter(|patch| patch.operation != PatchOperation::Delete)
            .map(|patch| patch.path.clone())
            .collect()
    }

    /// Every file that may be in the checkout while or after this deployment runs.
    pub fn owned(&self) -> BTreeSet<PatchPath> {
        let mut paths = self.writes();
        paths.extend(self.written_before.iter().cloned());
        paths
    }

    pub fn seen_blobs(&self) -> Vec<(u64, String)> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// `test` and `rev-parse` answer "no" by failing; anything else is a real error.
fn answered(result: ExecResult<ExecOutput>) -> Result<bool, ExecError> {
    match result {
        Ok(out) => Ok(out.status.success()),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(error),
    }
}

/// The first part of `path` that is a symbolic link; `checked` saves repeating round trips.
async fn symlink_in<'p>(
    cli: &OsCli<'_>,
    checkout: &str,
    path: &'p PatchPath,
    checked: &mut HashSet<String>,
) -> Result<Option<&'p str>, String> {
    for prefix in path.prefixes() {
        if checked.contains(prefix) {
            continue;
        }
        let full = format!("{checkout}/{prefix}");
        let link = cli.file_api().file(full.as_str()).is_symlink().run().await;
        if answered(link).map_err(|error| format!("Could not inspect {prefix}: {error}"))? {
            return Ok(Some(prefix));
        }
        checked.insert(prefix.to_string());
    }
    Ok(None)
}

/// Refuses anything that would write outside this checkout, or into a submodule.
async fn verify(cli: &OsCli<'_>, checkout: &str, patches: &[PlannedPatch]) -> Result<(), String> {
    let mut checked = HashSet::new();
    let mut plain_folders = HashSet::new();
    for patch in patches {
        let path = patch.path.as_str();
        if let Some(link) = symlink_in(cli, checkout, &patch.path, &mut checked).await? {
            return Err(format!(
                "Patch {path} refused: {link} is a symbolic link in the repository."
            ));
        }
        for folder in patch.path.prefixes().take_while(|prefix| *prefix != path) {
            if !plain_folders.insert(folder.to_string()) {
                continue;
            }
            let marker = format!("{checkout}/{folder}/.git");
            let found = cli.file_api().file(marker.as_str()).exists().run().await;
            if answered(found).map_err(|error| format!("Could not inspect {folder}: {error}"))? {
                return Err(format!("Patch {path} refused: it is inside the submodule {folder}."));
            }
        }
    }
    Ok(())
}

/// Removes files earlier patches wrote, so a removed patch does not linger; Git restores any it tracks.
pub(super) async fn clear<'p>(
    cli: &OsCli<'_>,
    checkout: &str,
    paths: impl IntoIterator<Item = &'p PatchPath>,
    log: &mut DeployLog,
) -> Result<(), String> {
    let mut checked = HashSet::new();
    for path in paths {
        let name = path.as_str();
        if let Some(link) = symlink_in(cli, checkout, path, &mut checked).await? {
            log.step(format!(
                "Warning: {name} was not cleared, because {link} is now a symbolic link"
            ))
            .await;
            continue;
        }
        let full = format!("{checkout}/{name}");
        match cli.file_api().file(full.as_str()).delete().run().await {
            Ok(_) => {}
            // Upstream may have made it a folder, which the checkout then owns.
            Err(ExecError::CommandFailed { .. }) => {
                log.step(format!("Warning: {name} could not be cleared")).await;
            }
            Err(error) => return Err(format!("Clearing {name} failed: {error}")),
        }
    }
    Ok(())
}

/// The blob the checked out commit has at `path`; `None` when it has none.
async fn committed_blob(cli: &OsCli<'_>, checkout: &str, path: &PatchPath) -> Result<Option<String>, String> {
    let git = Clone::clone(&cli.git()).with_repository(checkout);
    match git.rev_parse(&format!("HEAD:{}", path.as_str())).await {
        Ok(blob) => Ok(Some(blob).filter(|blob| !blob.is_empty())),
        Err(ExecError::CommandFailed { .. }) => Ok(None),
        Err(error) => Err(format!("Could not inspect {}: {error}", path.as_str())),
    }
}

fn drift_warning(patch: &PlannedPatch, committed: Option<&str>) -> Option<String> {
    let path = patch.path.as_str();
    let changed = matches!((patch.base_blob.as_deref(), committed), (Some(base), Some(now)) if base != now);
    let warning = match (patch.operation, committed) {
        (PatchOperation::Create, Some(_)) => format!("{path} already exists in the repository; the patch replaces it"),
        (PatchOperation::Update, None) => format!("{path} is not in the repository; the patch creates it"),
        (PatchOperation::Delete, None) => format!("{path} is not in the repository; there is nothing to delete"),
        (PatchOperation::Update, _) if changed => {
            format!("{path} changed in the repository since this patch was first applied; the patch replaces it")
        }
        (PatchOperation::Delete, _) if changed => {
            format!("{path} changed in the repository since this patch was first applied; it is still deleted")
        }
        _ => return None,
    };
    Some(format!("Warning: {warning}"))
}

/// Writes `set.apply` over the checkout. Every path is verified before the first change.
pub(super) async fn apply(cli: &OsCli<'_>, checkout: &str, set: &PatchSet, log: &mut DeployLog) -> Result<(), String> {
    if set.apply.is_empty() {
        return Ok(());
    }
    let count = set.apply.len();
    let noun = if count == 1 { "patch" } else { "patches" };
    log.step(format!("Applying {count} {noun}")).await;
    verify(cli, checkout, &set.apply).await?;
    for patch in &set.apply {
        let committed = committed_blob(cli, checkout, &patch.path).await?;
        if let Some(warning) = drift_warning(patch, committed.as_deref()) {
            log.step(warning).await;
        }
        if let (Some(id), None, Some(blob)) = (patch.id, &patch.base_blob, committed)
            && patch.operation != PatchOperation::Create
        {
            set.seen.lock().unwrap_or_else(PoisonError::into_inner).push((id, blob));
        }
        write_one(cli, checkout, patch, log).await?;
    }
    Ok(())
}

/// Puts an earlier deployment's patches back; the caller has checked out the commit they belong to.
pub(super) async fn reapply(
    cli: &OsCli<'_>,
    checkout: &str,
    patches: &[PlannedPatch],
    log: &mut DeployLog,
) -> Result<(), String> {
    verify(cli, checkout, patches).await?;
    for patch in patches {
        write_one(cli, checkout, patch, log).await?;
    }
    Ok(())
}

async fn write_one(cli: &OsCli<'_>, checkout: &str, patch: &PlannedPatch, log: &mut DeployLog) -> Result<(), String> {
    let path = patch.path.as_str();
    let full = format!("{checkout}/{path}");
    let Some(content) = &patch.content else {
        cli.file_api()
            .file(full.as_str())
            .delete()
            .run()
            .await
            .map_err(|error| format!("Deleting {path} failed: {error}"))?;
        log.step(format!("Patched {path} (delete)")).await;
        return Ok(());
    };
    if let Some((folder, _)) = path.rsplit_once('/') {
        ensure_dir(cli, &format!("{checkout}/{folder}")).await?;
    }
    let content = content.expose_secret();
    // Neither atomic nor with a mode, so a patched script stays executable.
    cli.file_api()
        .file(full.as_str())
        .write_stdin()
        .execute(content)
        .await
        .map_err(|error| format!("Writing {path} failed: {error}"))?;
    let verb = match patch.operation {
        PatchOperation::Create => "create",
        _ => "update",
    };
    let size = match content.len() {
        bytes if bytes < 1024 => format!("{bytes} B"),
        bytes => format!("{:.1} KiB", bytes as f64 / 1024.0),
    };
    log.step(format!("Patched {path} ({verb}, {size})")).await;
    Ok(())
}
