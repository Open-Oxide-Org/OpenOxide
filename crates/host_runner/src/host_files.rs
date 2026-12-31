//! The panel's file calls: read, change and list what it manages, directly, without a helper
//! process. Every path is confined to the request's root, which must itself sit inside the
//! policy's roots, and symlinks are followed only while they stay there.

use crate::capabilities::exec::Policy;
use crate::capabilities::exec::is_protected;
use agent_proto::Status;
use agent_proto::rpc::*;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

/// Written by server setup outside the roots; readable, never writable.
const SETUP_ACCESS_LOG: &str = "/etc/openoxide/traefik/logs/access.log";
const MAX_READS: usize = 64;
/// Room left under the link's 4 MiB message limit.
const MAX_READ_BYTES: u64 = 3 << 20;
const MAX_OPS: usize = 32;
const MAX_WRITE_BYTES: usize = 1 << 20;
const MAX_ENTRIES: usize = 5_000;
const MAX_DEPTH: u32 = 8;

fn denied() -> Status {
    Status::permission_denied("the path is outside the allowed roots")
}

fn failed(path: &Path, error: io::Error) -> Status {
    Status::internal(format!("{}: {error}", path.display()))
}

/// `path` with its deepest existing part resolved; a dangling symlink on the way is refused.
pub(crate) fn resolve(path: &Path) -> Result<PathBuf, Status> {
    for existing in path.ancestors() {
        match fs::symlink_metadata(existing) {
            Ok(_) => {
                let real = existing.canonicalize().map_err(|_| denied())?;
                let rest = path.strip_prefix(existing).map_err(|_| denied())?;
                return Ok(if rest.as_os_str().is_empty() {
                    real
                } else {
                    real.join(rest)
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(existing, error)),
        }
    }
    Err(denied())
}

fn plain(path: &str) -> bool {
    !path.contains('\0')
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// A request's root, resolved.
struct Root {
    given: PathBuf,
    real: PathBuf,
}

impl Root {
    fn new(policy: &Policy, root: &str) -> Result<Self, Status> {
        let given = PathBuf::from(root);
        let absolute = given.is_absolute() && root.strip_prefix('/').is_some_and(plain);
        if !absolute {
            return Err(denied());
        }
        let real = resolve(&given)?;
        let allowed = policy
            .fs_roots
            .iter()
            .filter_map(|allowed| resolve(allowed).ok())
            .any(|allowed| real.starts_with(allowed));
        if !allowed {
            return Err(denied());
        }
        Ok(Self { given, real })
    }

    /// Where `path` really is, if that is still inside the root.
    fn follow(&self, path: &str) -> Result<PathBuf, Status> {
        if !plain(path) {
            return Err(denied());
        }
        let real = resolve(&self.given.join(path))?;
        real.starts_with(&self.real).then_some(real).ok_or_else(denied)
    }

    /// Like [`follow`](Self::follow) for the parent only, so the last name is never followed.
    fn entry(&self, path: &str) -> Result<PathBuf, Status> {
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        if name.is_empty() || !plain(name) {
            return Err(denied());
        }
        Ok(self.follow(parent)?.join(name))
    }
}

/// `None` when there is no regular file at `path` that resolves under `within`.
fn open_file(path: &Path, within: &Path) -> Result<Option<File>, Status> {
    let opened = OpenOptions::new()
        .read(true)
        // A FIFO must not hang the call.
        .custom_flags(libc::O_NONBLOCK)
        .open(path);
    let file = match opened {
        Ok(file) => file,
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        Err(error) => return Err(failed(path, error)),
    };
    // What was opened, whatever the path has been swapped for since it was checked.
    let real = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).map_err(|error| failed(path, error))?;
    let regular = file.metadata().map_err(|error| failed(path, error))?.is_file();
    Ok((regular && real.starts_with(within)).then_some(file))
}

fn read_target(policy: &Policy, root: &str, path: &str) -> Result<Option<(PathBuf, PathBuf)>, Status> {
    if Path::new(root).join(path) == Path::new(SETUP_ACCESS_LOG) {
        let log = PathBuf::from(SETUP_ACCESS_LOG);
        return Ok(Some((log.clone(), log)));
    }
    let root = Root::new(policy, root)?;
    // An escaping link reads as absent, so one bad file does not fail the rest.
    Ok(root.follow(path).ok().map(|target| (target, root.real)))
}

fn read_files(policy: &Policy, request: &ReadHostFilesRequest) -> Result<HostFilesContent, Status> {
    if request.files.len() > MAX_READS {
        return Err(Status::invalid_argument("too many files in one read"));
    }
    let mut content = HostFilesContent::default();
    for read in &request.files {
        let mut info = HostFileInfo::default();
        if let Some((path, within)) = read_target(policy, &request.root, &read.path)?
            && let Some(mut file) = open_file(&path, &within)?
        {
            let size = file.metadata().map_err(|error| failed(&path, error))?.len();
            let room = MAX_READ_BYTES - content.data.len() as u64;
            let limit = read.max_bytes.min(room);
            let from = if read.from_end {
                size.saturating_sub(limit)
            } else {
                read.from_byte.min(size)
            };
            file.seek(SeekFrom::Start(from)).map_err(|error| failed(&path, error))?;
            let length = file
                .take(limit)
                .read_to_end(&mut content.data)
                .map_err(|error| failed(&path, error))? as u64;
            info = HostFileInfo {
                found: true,
                size,
                length,
                truncated: from + length < size,
            };
        }
        content.files.push(info);
    }
    Ok(content)
}

/// What is at `path`, without following it; refused unless absent or a regular file.
fn regular(path: &Path) -> Result<Option<fs::Metadata>, Status> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(metadata)),
        Ok(_) => Err(Status::failed_precondition(format!(
            "{} is not a regular file",
            path.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(path, error)),
    }
}

/// Writes beside `path` and renames over it, so readers never see a partial file.
fn replace(path: &Path, content: &[u8], mode: u32, owner: Option<(u32, u32)>) -> io::Result<()> {
    static STAGED: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let staged = path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        STAGED.fetch_add(1, Ordering::Relaxed)
    ));
    let write = || {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staged)?;
        file.write_all(content)?;
        if let Some((uid, gid)) = owner {
            // Only root can give a file away; otherwise it is already the agent's.
            let _ = fchown(&file, Some(uid), Some(gid));
        }
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()?;
        fs::rename(&staged, path)
    };
    let written = write();
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written
}

/// The agent's own files are read-only to every caller.
fn guard(policy: &Policy, target: &Path) -> Result<(), Status> {
    match is_protected(policy, target, false) {
        true => Err(denied()),
        false => Ok(()),
    }
}

fn apply(policy: &Policy, root: &Root, op: &HostFileOp) -> Result<HostFileChange, Status> {
    match op {
        HostFileOp::Mkdir { path } => {
            let target = root.follow(path)?;
            if target.is_dir() {
                return Ok(HostFileChange::Unchanged);
            }
            fs::create_dir_all(&target).map_err(|error| failed(&target, error))?;
        }
        HostFileOp::Write {
            path,
            content,
            mode,
            backup,
            create_only,
        } => {
            if content.len() > MAX_WRITE_BYTES {
                return Err(Status::resource_exhausted("the file is too large to write"));
            }
            let target = root.entry(path)?;
            guard(policy, &target)?;
            let existing = regular(&target)?;
            let (mut mode, mut owner) = (mode & 0o777, None);
            if let Some(existing) = &existing {
                if *create_only {
                    return Ok(HostFileChange::Exists);
                }
                let current = fs::read(&target).map_err(|error| failed(&target, error))?;
                if current == content.as_bytes() {
                    return Ok(HostFileChange::Unchanged);
                }
                (mode, owner) = (existing.mode() & 0o7777, Some((existing.uid(), existing.gid())));
                if *backup {
                    let mut copy = target.clone().into_os_string();
                    copy.push(".bak");
                    let copy = PathBuf::from(copy);
                    replace(&copy, &current, mode, owner).map_err(|error| failed(&copy, error))?;
                }
            }
            replace(&target, content.as_bytes(), mode, owner).map_err(|error| failed(&target, error))?;
        }
        HostFileOp::Touch { path, mode } => {
            let target = root.entry(path)?;
            guard(policy, &target)?;
            let mode = mode & 0o777;
            match regular(&target)? {
                Some(existing) if existing.mode() & 0o7777 == mode => return Ok(HostFileChange::Unchanged),
                Some(_) => fs::set_permissions(&target, Permissions::from_mode(mode))
                    .map_err(|error| failed(&target, error))?,
                None => replace(&target, b"", mode, None).map_err(|error| failed(&target, error))?,
            }
        }
        HostFileOp::Delete { path } => {
            let target = root.entry(path)?;
            guard(policy, &target)?;
            match fs::remove_file(&target) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HostFileChange::Unchanged),
                Err(error) => return Err(failed(&target, error)),
            }
        }
    }
    Ok(HostFileChange::Changed)
}

fn apply_files(policy: &Policy, request: &ApplyHostFilesRequest) -> Result<HostFileChanges, Status> {
    if request.ops.len() > MAX_OPS {
        return Err(Status::invalid_argument("too many changes in one call"));
    }
    let root = Root::new(policy, &request.root)?;
    let changes = request
        .ops
        .iter()
        .map(|op| apply(policy, &root, op))
        .collect::<Result<_, _>>()?;
    Ok(HostFileChanges { changes })
}

fn list_tree(policy: &Policy, request: &ListHostTreeRequest) -> Result<HostTree, Status> {
    let root = Root::new(policy, &request.root)?;
    let mut tree = HostTree::default();
    let max_depth = request.max_depth.min(MAX_DEPTH);
    let mut pending = vec![(root.real.clone(), 1)];
    while let Some((directory, depth)) = pending.pop() {
        let listing = match fs::read_dir(&directory) {
            Ok(listing) => listing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(failed(&directory, error)),
        };
        for entry in listing.flatten() {
            // Does not follow symlinks.
            let Ok(metadata) = entry.metadata() else { continue };
            if !metadata.is_dir() && !metadata.is_file() {
                continue;
            }
            let path = entry.path();
            let Some(relative) = path.strip_prefix(&root.real).ok().and_then(Path::to_str) else {
                continue;
            };
            if tree.entries.len() == MAX_ENTRIES {
                return Err(Status::resource_exhausted("the folder holds too many entries"));
            }
            let modified_at = metadata
                .modified()
                .ok()
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            tree.entries.push(HostTreeEntry {
                path: relative.to_string(),
                is_directory: metadata.is_dir(),
                size: metadata.len(),
                modified_at,
            });
            if metadata.is_dir() && depth < max_depth {
                pending.push((path, depth + 1));
            }
        }
    }
    Ok(tree)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Status> + Send + 'static) -> Result<T, Status> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Status::internal(error.to_string()))?
}

pub(crate) async fn read_host_files(policy: Policy, request: ReadHostFilesRequest) -> Result<HostFilesContent, Status> {
    blocking(move || read_files(&policy, &request)).await
}

pub(crate) async fn apply_host_files(
    policy: Policy,
    request: ApplyHostFilesRequest,
) -> Result<HostFileChanges, Status> {
    blocking(move || apply_files(&policy, &request)).await
}

pub(crate) async fn list_host_tree(policy: Policy, request: ListHostTreeRequest) -> Result<HostTree, Status> {
    blocking(move || list_tree(&policy, &request)).await
}
