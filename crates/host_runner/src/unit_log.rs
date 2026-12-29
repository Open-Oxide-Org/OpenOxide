//! The panel's log files on this host: followed here so that each line leaves as it is written,
//! and written here for the logs the panel composes but does not keep.

use agent_proto::Status;
use agent_proto::rpc::{TailUnitLogRequest, UnitLogChunk, WriteUnitLogRequest};
use agent_proto::wire::Out;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

/// The only units whose logs may be asked for: package operations and the panel's own logs.
const PREFIXES: [&str; 2] = ["openoxide-pkg-", WRITABLE];
/// A unit's output is its own; only these files take the panel's text.
const WRITABLE: &str = "openoxide-log-";
const EVERY: Duration = Duration::from_millis(50);
const CHUNK: u64 = 64 * 1024;

pub(crate) fn tail(dir: &Path, request: TailUnitLogRequest) -> Result<Out<UnitLogChunk>, Status> {
    let path = file(dir, &request.unit, &PREFIXES)?;
    let (tx, rx) = mpsc::channel(4);
    tokio::spawn(follow(path, request.from, tx));
    Ok(Box::pin(ReceiverStream::new(rx)))
}

pub(crate) async fn write(dir: &Path, request: WriteUnitLogRequest) -> Result<(), Status> {
    let path = file(dir, &request.unit, &[WRITABLE])?;
    let failed = |error: std::io::Error| Status::internal(error.to_string());
    if request.remove {
        return match tokio::fs::remove_file(path).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(failed(error)),
            _ => Ok(()),
        };
    }
    tokio::fs::create_dir_all(dir).await.map_err(failed)?;
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .await
        .map_err(failed)?;
    let size = file.metadata().await.map_err(failed)?.len();
    let offset = request.offset.unwrap_or(size);
    if offset > size {
        return Err(Status::failed_precondition("the log is shorter than the offset"));
    }
    file.set_len(offset).await.map_err(failed)?;
    file.seek(SeekFrom::Start(offset)).await.map_err(failed)?;
    file.write_all(request.data.as_bytes()).await.map_err(failed)?;
    file.flush().await.map_err(failed)
}

fn file(dir: &Path, unit: &str, allowed: &[&str]) -> Result<PathBuf, Status> {
    let named = allowed
        .iter()
        .find_map(|prefix| unit.strip_prefix(prefix))
        .is_some_and(|id| {
            !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if !named {
        return Err(Status::permission_denied("not a panel unit"));
    }
    Ok(dir.join(format!("{unit}.log")))
}

async fn follow(path: PathBuf, mut offset: u64, tx: mpsc::Sender<Result<UnitLogChunk, Status>>) {
    loop {
        // Not written yet, or already cleaned up: the panel decides when to stop.
        let data = read(&path, offset).await.unwrap_or_default();
        if data.is_empty() {
            tokio::select! {
                () = tokio::time::sleep(EVERY) => continue,
                () = tx.closed() => return,
            }
        }
        let chunk = UnitLogChunk { offset, data };
        offset += chunk.data.len() as u64;
        let full = chunk.data.len() as u64 >= CHUNK;
        if tx.send(Ok(chunk)).await.is_err() {
            return;
        }
        // Lines written close together leave together.
        if !full {
            tokio::time::sleep(EVERY).await;
        }
    }
}

async fn read(path: &Path, from: u64) -> std::io::Result<Vec<u8>> {
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(SeekFrom::Start(from)).await?;
    let mut data = Vec::new();
    file.take(CHUNK).read_to_end(&mut data).await?;
    Ok(data)
}
