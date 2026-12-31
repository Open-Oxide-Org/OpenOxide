//! A server's mounts and folder sizes, asked of the host each time and never stored. A scan reads
//! a lot of disk, so a host runs one at a time and it can be cancelled.

use agent_proto::message::StreamKind;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use agent_proto::rpc::ScanFolderRequest;
use agent_proto::{AgentClient, Code, Status};
use os::OsCli;
use os::disk::usage::{FolderUsage, MountUsage, SCAN_TIME_LIMIT, UsageError};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;

use super::executor::ServerExecutor;
use super::file_policy::{PathWarning, RemotePath};
use super::files::{self, FileError};
use crate::models::Server;

const MOUNTS_TIMEOUT: Duration = Duration::from_secs(30);
/// The walk's own limit, and time for its answer to travel.
const SCAN_REPLY_LIMIT: Duration = SCAN_TIME_LIMIT.saturating_add(Duration::from_secs(15));

static SCANS: LazyLock<Mutex<HashMap<u64, CancellationToken>>> = LazyLock::new(Mutex::default);

#[derive(Debug, thiserror::Error)]
pub enum DiskUsageError {
    #[error("A scan is already running on this server.")]
    Busy,
    #[error(transparent)]
    Files(#[from] FileError),
    #[error(transparent)]
    Usage(#[from] UsageError),
    #[error("The server did not answer in time.")]
    Slow,
    #[error("{0}")]
    Agent(String),
}

fn scans() -> MutexGuard<'static, HashMap<u64, CancellationToken>> {
    SCANS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The one scan a server may have. Dropping it, also when the request is abandoned, frees the slot.
pub struct ScanSlot {
    server: u64,
    cancel: CancellationToken,
}

impl ScanSlot {
    pub fn claim(server: u64) -> Result<Self, DiskUsageError> {
        let mut scans = scans();
        if scans.contains_key(&server) {
            return Err(DiskUsageError::Busy);
        }
        let cancel = CancellationToken::new();
        scans.insert(server, cancel.clone());
        Ok(Self { server, cancel })
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl Drop for ScanSlot {
    fn drop(&mut self) {
        scans().remove(&self.server);
    }
}

/// Stops the scan running on `server`, if there is one.
pub fn cancel(server: u64) {
    if let Some(cancel) = scans().get(&server) {
        cancel.cancel();
    }
}

/// The host's own answer when it can give one.
async fn typed<T, F>(
    server: &Server,
    kind: StreamKind,
    call: impl FnOnce(AgentClient) -> F,
) -> Result<Option<Result<T, Status>>, FileError>
where
    F: Future<Output = Result<T, Status>>,
{
    let executor = ServerExecutor::new(server).map_err(FileError::Unreachable)?;
    Ok(executor.typed(kind, call).await)
}

fn refused(status: Status) -> DiskUsageError {
    match status.code() {
        Code::NotFound => UsageError::NotAFolder.into(),
        Code::FailedPrecondition => UsageError::Unsupported.into(),
        _ => DiskUsageError::Agent(status.message().to_owned()),
    }
}

pub async fn mounts(server: &Server) -> Result<Vec<MountUsage>, DiskUsageError> {
    let read = async {
        if let Some(reply) = typed(server, StreamKind::ListMounts, async |client| {
            client.list_mounts().await
        })
        .await?
        {
            return Ok(reply.map_err(refused)?.mounts);
        }
        let executor = files::connect(server).await?;
        let mounts = OsCli::new(&executor).disk().mount_usage().run().await;
        Ok(mounts.map_err(UsageError::from)?)
    };
    timeout(MOUNTS_TIMEOUT, read).await.map_err(|_| DiskUsageError::Slow)?
}

pub async fn scan(server: &Server, path: &RemotePath) -> Result<FolderUsage, DiskUsageError> {
    if path.warning() == Some(PathWarning::Kernel) {
        return Err(FileError::Invalid("/proc, /sys and /dev take no space on disk.".into()).into());
    }
    let slot = ScanSlot::claim(server.id)?;
    let request = ScanFolderRequest {
        path: path.as_str().to_owned(),
    };
    // Dropping the call is what stops the walk on the host.
    let native = tokio::select! {
        reply = typed(server, StreamKind::ScanFolder, async |client| client.scan_folder(request).await) => reply?,
        () = slot.cancel.cancelled() => return Err(UsageError::Cancelled.into()),
        () = tokio::time::sleep(SCAN_REPLY_LIMIT) => return Err(DiskUsageError::Slow),
    };
    if let Some(reply) = native {
        return reply.map_err(refused);
    }
    let executor = files::connect(server).await?;
    let usage = OsCli::new(&executor)
        .disk()
        .folder_usage(path.as_str())
        .run_cancelled(&slot.cancel)
        .await?;
    Ok(usage)
}
