//! Follows the log file of one of the panel's transient units, reading it here so that each line
//! leaves as it is written instead of waiting for the panel to ask.

use agent_proto::Status;
use agent_proto::rpc::{TailUnitLogRequest, UnitLogChunk};
use agent_proto::wire::Out;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

/// The only units whose logs may be asked for.
const PREFIX: &str = "openoxide-pkg-";
const EVERY: Duration = Duration::from_millis(50);
const CHUNK: u64 = 64 * 1024;

pub(crate) fn tail(dir: &Path, request: TailUnitLogRequest) -> Result<Out<UnitLogChunk>, Status> {
    let named = request
        .unit
        .strip_prefix(PREFIX)
        .is_some_and(|id| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()));
    if !named {
        return Err(Status::permission_denied("not a panel unit"));
    }
    let path = dir.join(format!("{}.log", request.unit));
    let (tx, rx) = mpsc::channel(4);
    tokio::spawn(follow(path, request.from, tx));
    Ok(Box::pin(ReceiverStream::new(rx)))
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
