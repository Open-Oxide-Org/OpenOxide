//! Patchfiles: full-file changes written over a service's checkout after Git and before the build.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Mutex, PoisonError};

use host_tasks::{PatchFile, PatchKind, Secret, SeenBlobs};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

use super::secrets::inline_secrets;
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
}

/// One patch as a deployment applies it.
#[derive(Clone)]
pub struct PlannedPatch {
    /// The saved row; `None` for one read back from a deployment's snapshot.
    pub id: Option<u64>,
    pub path: PatchPath,
    pub operation: PatchOperation,
    pub(super) content: Option<SecretString>,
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

    /// This patch as a host writes it.
    pub(super) fn to_file(&self) -> PatchFile {
        PatchFile {
            id: self.id,
            path: self.path.as_str().to_string(),
            operation: match self.operation {
                PatchOperation::Create => PatchKind::Create,
                PatchOperation::Update => PatchKind::Update,
                PatchOperation::Delete => PatchKind::Delete,
            },
            content: self
                .content
                .as_ref()
                .map(|content| Secret::new(content.expose_secret())),
            base_blob: self.base_blob.clone(),
        }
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
    pub(super) seen: Mutex<Vec<(u64, String)>>,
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

    pub(super) fn keep_seen(&self, blobs: SeenBlobs) {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).extend(blobs);
    }

    pub fn seen_blobs(&self) -> Vec<(u64, String)> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}
