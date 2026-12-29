//! Mounted filesystems and the size of one folder's children. Both are read on demand, bounded in
//! time and in rows, and nothing is kept.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::exec::{CommandExecutor, ExecError, ExecResult};

/// The most children of one folder a scan returns, largest first.
pub const ENTRY_LIMIT: usize = 300;
/// The longest a scan walks the disk before it answers with what it has.
pub const SCAN_TIME_LIMIT: Duration = Duration::from_secs(45);

/// `df` can hang on a dead network mount, so each call has its own deadline.
const MOUNTS_SCRIPT: &str = r#"export LC_ALL=C
printf 'S\n'
timeout 10 df -PkT 2>/dev/null
printf 'I\n'
timeout 10 df -Pi 2>/dev/null
exit 0"#;

/// `$1` is the folder, `$2` the seconds allowed and `$3` the rows kept. One filesystem, idle I/O
/// priority, and only this level: `du` prints each child as it finishes, so a timeout keeps those.
const SCAN_SCRIPT: &str = r#"export LC_ALL=C
cd -P -- "$1" 2>/dev/null || exit 70
command -v timeout >/dev/null 2>&1 || exit 78
low=
if command -v ionice >/dev/null 2>&1 && ionice -c3 true 2>/dev/null; then low='ionice -c3'; fi
line=
if command -v stdbuf >/dev/null 2>&1; then line='stdbuf -oL'; fi
printf 'P\t%s\n' "$(pwd -P)"
tab=$(printf '\t')
$low nice -n 19 timeout "$2" $line du -x -k -a -d 1 . 2>/dev/null |
    sort -S 32M -k1,1nr |
    head -n "$3" |
    while IFS="$tab" read -r size name; do
        if [ -L "$name" ]; then kind=l; elif [ -d "$name" ]; then kind=d; else kind=f; fi
        printf 'E\t%s\t%s\t%s\n' "$kind" "$size" "$name"
    done
exit 0"#;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inodes {
    pub total: u64,
    pub used: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountUsage {
    pub path: String,
    pub device: String,
    pub filesystem: String,
    pub size: u64,
    pub used: u64,
    /// What an unprivileged process can still write, which root's reserve makes less than `size - used`.
    pub available: u64,
    /// `None` where the filesystem allocates them as it goes, as btrfs does.
    pub inodes: Option<Inodes>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageKind {
    Directory,
    File,
    Symlink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageEntry {
    pub name: String,
    pub kind: UsageKind,
    /// Allocated on disk, not the apparent length.
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderUsage {
    /// The folder scanned, with symlinks followed.
    pub path: String,
    /// `None` when the scan ran out of time before the folder was summed.
    pub total: Option<u64>,
    /// Largest first.
    pub entries: Vec<UsageEntry>,
    /// Only the largest [`ENTRY_LIMIT`] children are listed.
    pub truncated: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum UsageError {
    #[error("That folder does not exist or cannot be opened.")]
    NotAFolder,
    #[error("This host has no `timeout` command, so a scan cannot be bounded.")]
    Unsupported,
    #[error("The scan was cancelled.")]
    Cancelled,
    #[error("The host returned disk usage that could not be read.")]
    Garbled,
    #[error(transparent)]
    Exec(ExecError),
}

impl From<ExecError> for UsageError {
    fn from(error: ExecError) -> Self {
        match error {
            ExecError::CommandFailed { code: Some(70), .. } => Self::NotAFolder,
            ExecError::CommandFailed { code: Some(78), .. } => Self::Unsupported,
            ExecError::StreamCancelled => Self::Cancelled,
            other => Self::Exec(other),
        }
    }
}

pub struct MountUsageBuilder<'a> {
    executor: &'a CommandExecutor,
}

impl<'a> MountUsageBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor) -> Self {
        Self { executor }
    }

    pub async fn run(self) -> ExecResult<Vec<MountUsage>> {
        let output = self.executor.run("sh", ["-c", MOUNTS_SCRIPT]).await?;
        Ok(parse_mounts(&output.stdout))
    }
}

pub struct FolderUsageBuilder<'a> {
    executor: &'a CommandExecutor,
    path: String,
    limit: usize,
    time_limit: Duration,
}

impl<'a> FolderUsageBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, path: String) -> Self {
        Self {
            executor,
            path,
            limit: ENTRY_LIMIT,
            time_limit: SCAN_TIME_LIMIT,
        }
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit.clamp(1, ENTRY_LIMIT);
        self
    }

    pub fn time_limit(mut self, time_limit: Duration) -> Self {
        self.time_limit = time_limit.min(SCAN_TIME_LIMIT);
        self
    }

    /// `path` is passed as an argument, never read as shell. Cancelling stops the walk.
    pub async fn run_cancelled(self, cancel: &CancellationToken) -> Result<FolderUsage, UsageError> {
        let seconds = self.time_limit.as_secs().max(1).to_string();
        // The folder's own total sorts first, and one more row shows there were too many.
        let rows = (self.limit + 2).to_string();
        let args = ["-c", SCAN_SCRIPT, "sh", self.path.as_str(), &seconds, &rows];
        let output = self.executor.run_cancelled("sh", args, cancel).await?;
        parse_folder(&output.stdout, self.limit).ok_or(UsageError::Garbled)
    }
}

/// Filesystems held in memory or mirroring another, which say nothing about a disk filling up.
fn is_virtual(filesystem: &str, path: &str) -> bool {
    matches!(
        filesystem,
        "tmpfs" | "devtmpfs" | "squashfs" | "efivarfs" | "ramfs" | "nsfs"
    ) || filesystem == "overlay" && path != "/"
}

/// The columns of a `df -P` row: `before` of them, then the mount path, which may hold spaces.
fn columns(line: &str, before: usize) -> Option<(Vec<&str>, String)> {
    let mut words = line.split_whitespace();
    let columns: Vec<&str> = words.by_ref().take(before).collect();
    let path = words.collect::<Vec<_>>().join(" ");
    (columns.len() == before && path.starts_with('/')).then_some((columns, path))
}

pub fn parse_mounts(output: &str) -> Vec<MountUsage> {
    let mut space = Vec::new();
    let mut inodes = HashMap::new();
    let mut in_inodes = false;
    for line in output.lines() {
        match line {
            "S" => in_inodes = false,
            "I" => in_inodes = true,
            _ if in_inodes => {
                if let Some((column, path)) = columns(line, 5)
                    && let (Ok(total), Ok(used)) = (column[1].parse::<u64>(), column[2].parse::<u64>())
                    && total > 0
                {
                    inodes.insert(path, Inodes { total, used });
                }
            }
            _ => {
                if let Some((column, path)) = columns(line, 6)
                    && !is_virtual(column[1], &path)
                    && let (Ok(size), Ok(used), Ok(available)) = (
                        column[2].parse::<u64>(),
                        column[3].parse::<u64>(),
                        column[4].parse::<u64>(),
                    )
                    && size > 0
                {
                    space.push(MountUsage {
                        device: column[0].to_owned(),
                        filesystem: column[1].to_owned(),
                        size: size * 1024,
                        used: used * 1024,
                        available: available * 1024,
                        inodes: None,
                        path,
                    });
                }
            }
        }
    }
    for mount in &mut space {
        mount.inodes = inodes.get(&mount.path).cloned();
    }
    space.sort_by(|a, b| a.path.cmp(&b.path));
    space
}

/// `None` when the folder line is missing altogether.
pub fn parse_folder(output: &str, limit: usize) -> Option<FolderUsage> {
    let mut path = None;
    let mut total = None;
    let mut entries = Vec::new();
    for line in output.lines() {
        if let Some(folder) = line.strip_prefix("P\t") {
            path = Some(folder.to_owned());
            continue;
        }
        let mut fields = line.splitn(4, '\t');
        let (Some("E"), Some(kind), Some(size), Some(name)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(size) = size.parse::<u64>().map(|kib| kib * 1024) else {
            continue;
        };
        if name == "." {
            total = Some(size);
            continue;
        }
        // A name holding a newline arrives in pieces, which this drops.
        let Some(name) = name.strip_prefix("./") else {
            continue;
        };
        let kind = match kind {
            "d" => UsageKind::Directory,
            "l" => UsageKind::Symlink,
            _ => UsageKind::File,
        };
        entries.push(UsageEntry {
            name: name.to_owned(),
            kind,
            size,
        });
    }
    let truncated = entries.len() > limit;
    entries.truncate(limit);
    Some(FolderUsage {
        path: path?,
        total,
        entries,
        truncated,
    })
}
