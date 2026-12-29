use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::Value;
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::config::logs::Logs;
use crate::models::Server;
use crate::services::{host_store, log_watch};

/// Which table a log belongs to; each kind has its own directory under the log root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Deployment,
    ServerSetup,
    AgentCommand,
    ScheduleRun,
    BackupRun,
    WorkflowRun,
    PackageRun,
    Schedule,
    ServiceBackup,
    PanelBackup,
    CleanupRun,
}

impl LogKind {
    pub fn dir(self) -> &'static str {
        match self {
            Self::Deployment => "deployments",
            Self::ServerSetup => "server-setups",
            Self::AgentCommand => "agent-commands",
            Self::ScheduleRun => "schedule-runs",
            Self::BackupRun => "backup-runs",
            Self::WorkflowRun => "workflow-runs",
            Self::PackageRun => "package-runs",
            Self::Schedule => "schedules",
            Self::ServiceBackup => "service-backups",
            Self::PanelBackup => "panel-backups",
            Self::CleanupRun => "cleanup-runs",
        }
    }

    /// The value stored in `log_path`: relative to the log root, so moving the root breaks nothing.
    pub fn path(self, id: u64) -> String {
        format!("{}/{id}.log", self.dir())
    }
}

fn root() -> PathBuf {
    PathBuf::from(&laravel::config().section::<Logs>().dir)
}

/// The file a stored path points at, or `None` when it could escape the log root.
pub fn resolve(log_path: &str) -> Option<PathBuf> {
    let relative = Path::new(log_path);
    let safe = !log_path.is_empty()
        && relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
    safe.then(|| root().join(relative))
}

fn unsafe_path(log_path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("unsafe log path {log_path:?}"))
}

/// Replaces the file's contents, creating it (and its directory) when missing. The new text is
/// renamed into place, so a reader following the log never sees a half-written file.
pub async fn write(log_path: &str, text: &str) -> io::Result<()> {
    if let Some(host) = host_store::parse(log_path) {
        return host.write(text).await;
    }
    static WRITES: AtomicU64 = AtomicU64::new(0);

    let file = resolve(log_path).ok_or_else(|| unsafe_path(log_path))?;
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).await?;
    }
    let staging = file.with_extension(format!("tmp-{}", WRITES.fetch_add(1, Ordering::Relaxed)));
    fs::write(&staging, text).await?;
    let renamed = fs::rename(&staging, &file).await;
    if renamed.is_err() {
        let _ = fs::remove_file(&staging).await;
    }
    renamed
}

pub async fn append(log_path: &str, text: &str) -> io::Result<()> {
    if let Some(host) = host_store::parse(log_path) {
        return host.append(text).await;
    }
    let file = resolve(log_path).ok_or_else(|| unsafe_path(log_path))?;
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).await?;
    }
    let mut handle = fs::OpenOptions::new().create(true).append(true).open(file).await?;
    handle.write_all(text.as_bytes()).await?;
    // Tokio writes behind; readers are told only once it is in the file.
    handle.flush().await
}

/// Stores a run's whole log and answers the path to record. A new log goes to `server` when its
/// agent can take it and stays there; otherwise, and when that host is lost, it is a panel file.
pub async fn save(
    server: Option<&Server>,
    kind: LogKind,
    id: u64,
    current: Option<&str>,
    text: &str,
) -> io::Result<String> {
    let host = match (current, server) {
        (Some(path), _) => host_store::parse(path).map(|_| path.to_string()),
        (None, Some(server)) => host_store::claim(server, kind, id).await,
        (None, None) => None,
    };
    if let Some(path) = host {
        match write(&path, text).await {
            Ok(()) => return Ok(path),
            Err(error) => tracing::warn!(%error, "the host did not take the log; keeping it on the panel"),
        }
    }
    let path = kind.path(id);
    write(&path, text).await?;
    // A page following a log that just left its host is waiting on this signal.
    log_watch::touch(&path).await;
    Ok(path)
}

/// The log's size in bytes. For a log on a host, what this process has written to it.
pub async fn size(log_path: &str) -> u64 {
    if let Some(host) = host_store::parse(log_path) {
        return host.written();
    }
    match resolve(log_path) {
        Some(file) => fs::metadata(file).await.map(|file| file.len()).unwrap_or_default(),
        None => 0,
    }
}

/// The whole log; empty when there is no path or the file is gone.
pub async fn read(log_path: Option<&str>) -> String {
    read_from(log_path, 0).await.0
}

/// The text past byte `from` (moved forward to a character boundary) and the file's total size.
pub async fn read_from(log_path: Option<&str>, from: usize) -> (String, usize) {
    if let Some(host) = log_path.and_then(host_store::parse) {
        return host.read_from(from).await;
    }
    let Some(file) = log_path.and_then(resolve) else {
        return (String::new(), 0);
    };
    let read = async {
        let mut handle = fs::File::open(file).await?;
        let size = handle.metadata().await?.len();
        let start = (from as u64).min(size);
        handle.seek(io::SeekFrom::Start(start)).await?;
        let mut bytes = Vec::new();
        handle.read_to_end(&mut bytes).await?;
        let skip = bytes
            .iter()
            .take_while(|byte| (**byte & 0b1100_0000) == 0b1000_0000)
            .count();
        let text = String::from_utf8_lossy(&bytes[skip..]).into_owned();
        Ok::<_, io::Error>((text, (start as usize) + bytes.len()))
    };
    read.await.unwrap_or_default()
}

/// What a log page first loads, and the least a list row carries.
pub const TAIL_BYTES: u64 = 16 * 1024;
/// How much each "load older" read adds.
pub const OLDER_BYTES: u64 = 64 * 1024;

/// Which part of a log to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkAt {
    /// The newest lines.
    Tail,
    /// What ends at this byte, never reaching back past `after`.
    Before { before: u64, after: u64 },
    /// What was written since this byte; the tail when the file grew too far past it, and an
    /// empty piece at its end when it shrank.
    From(u64),
}

/// A piece of a log. `start` and `offset` are the file positions of its first and past its last byte.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct LogChunk {
    pub text: String,
    pub start: u64,
    pub offset: u64,
}

/// The span of a `size` byte log that `at` asks for, and a position before it that is known to be
/// a boundary.
pub fn bounds(size: u64, at: ChunkAt) -> (u64, u64, u64) {
    match at {
        ChunkAt::Before { before, after } => {
            let end = before.min(size);
            let after = after.min(end);
            (end.saturating_sub(OLDER_BYTES).max(after), end, after)
        }
        ChunkAt::From(from) if size.saturating_sub(from) <= OLDER_BYTES => (from.min(size), size, from.min(size)),
        ChunkAt::Tail | ChunkAt::From(_) => (size.saturating_sub(TAIL_BYTES), size, 0),
    }
}

/// The chunk in `bytes`, which begin one byte before `start` when `start` is past `floor`.
pub fn piece(bytes: &[u8], start: u64, floor: u64) -> LogChunk {
    let lead = u64::from(start > floor);
    let skip = if lead == 0 {
        0
    } else {
        match bytes.iter().position(|byte| *byte == b'\n') {
            Some(newline) if newline + 1 < bytes.len() => newline + 1,
            _ => {
                1 + bytes
                    .iter()
                    .skip(1)
                    .take_while(|byte| (**byte & 0b1100_0000) == 0b1000_0000)
                    .count()
            }
        }
    };
    let skip = skip.min(bytes.len());
    LogChunk {
        text: String::from_utf8_lossy(&bytes[skip..]).into_owned(),
        start: start - lead + skip as u64,
        offset: start - lead + bytes.len() as u64,
    }
}

/// A bounded piece of the log. One that starts mid-file starts on a line, unless a single line
/// is longer than the whole piece.
pub async fn chunk(log_path: Option<&str>, at: ChunkAt) -> LogChunk {
    match log_path.and_then(host_store::parse) {
        Some(host) => host.chunk(at).await,
        None => panel_chunk(log_path, at).await,
    }
}

/// [`chunk`] of a file on the panel.
pub async fn panel_chunk(log_path: Option<&str>, at: ChunkAt) -> LogChunk {
    let Some(file) = log_path.and_then(resolve) else {
        return LogChunk::default();
    };
    let read = async {
        let mut handle = fs::File::open(file).await?;
        let size = handle.metadata().await?.len();
        let (start, end, floor) = bounds(size, at);
        // One byte early shows whether `start` already begins a line.
        let lead = u64::from(start > floor);
        handle.seek(io::SeekFrom::Start(start - lead)).await?;
        let mut bytes = Vec::new();
        handle.take(end - start + lead).read_to_end(&mut bytes).await?;
        Ok::<_, io::Error>(piece(&bytes, start, floor))
    };
    read.await.unwrap_or_default()
}

/// At most the last `max_bytes` of the log, starting on a character boundary.
pub async fn tail(log_path: Option<&str>, max_bytes: u64) -> String {
    if let Some(host) = log_path.and_then(host_store::parse) {
        return host.tail(max_bytes).await;
    }
    let Some(file) = log_path.and_then(resolve) else {
        return String::new();
    };
    let read = async {
        let mut handle = fs::File::open(file).await?;
        let size = handle.metadata().await?.len();
        let start = size.saturating_sub(max_bytes);
        handle.seek(io::SeekFrom::Start(start)).await?;
        let mut bytes = Vec::new();
        handle.read_to_end(&mut bytes).await?;
        let skip = if start > 0 {
            bytes
                .iter()
                .take_while(|byte| (**byte & 0b1100_0000) == 0b1000_0000)
                .count()
        } else {
            0
        };
        Ok::<_, io::Error>(String::from_utf8_lossy(&bytes[skip..]).into_owned())
    };
    read.await.unwrap_or_default()
}

/// Removes the file; a missing one is already what the caller wants.
pub async fn delete(log_path: Option<&str>) {
    if let Some(host) = log_path.and_then(host_store::parse) {
        host.delete().await;
        return;
    }
    let Some(file) = log_path.and_then(resolve) else {
        return;
    };
    if let Err(error) = fs::remove_file(&file).await
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(path = %file.display(), %error, "could not delete log file");
    }
}

pub async fn delete_all(paths: Vec<String>) {
    // A host that did not answer is not asked again for each of its other files.
    let mut lost = Vec::new();
    for path in &paths {
        match host_store::parse(path) {
            Some(host) if lost.contains(&host.server_id) => {}
            Some(host) => {
                if !host.delete().await {
                    lost.push(host.server_id);
                }
            }
            None => delete(Some(path)).await,
        }
    }
}

/// The record as JSON with the end of its log file under `key`. When the file holds more,
/// `{key}_start` says where the text begins, so a page can ask for what came before.
pub async fn embed<T: Serialize>(record: &T, key: &str, log_path: Option<&str>) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or_default();
    if let Value::Object(map) = &mut value {
        // A page must not wait on a host that is not connected; its log loads when it is.
        let tail = match log_path.and_then(host_store::parse) {
            Some(host) if !host.linked().await => LogChunk::default(),
            _ => chunk(log_path, ChunkAt::Tail).await,
        };
        if tail.start > 0 {
            map.insert(format!("{key}_start"), tail.start.into());
        }
        map.insert(
            key.to_string(),
            if tail.text.is_empty() {
                Value::Null
            } else {
                Value::String(tail.text)
            },
        );
    }
    value
}

/// [`embed`] over a list.
pub async fn embed_each<T: Serialize>(records: &[T], key: &str, log_path: fn(&T) -> Option<&str>) -> Vec<Value> {
    let mut values = Vec::with_capacity(records.len());
    for record in records {
        values.push(embed(record, key, log_path(record)).await);
    }
    values
}

/// The ids that have a log file of this kind.
pub async fn list(kind: LogKind) -> Vec<u64> {
    let Some(dir) = resolve(kind.dir()) else {
        return Vec::new();
    };
    let Ok(mut entries) = fs::read_dir(dir).await else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".log"))
            .and_then(|id| id.parse().ok())
        {
            ids.push(id);
        }
    }
    ids
}
