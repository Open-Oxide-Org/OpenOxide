//! Copies a package run's output into its panel log, from where both the follower job and an open
//! page's [`LogTail`] leave off. The tail is the host's own, pushed as the file grows; a worker
//! that holds no link, an SSH server or an older agent leaves the job's reads to do it alone.

use agent_proto::message::StreamKind;
use agent_proto::rpc::{TailUnitLogRequest, UnitLogChunk};
use agent_proto::{Status, Streaming};
use laravel::db;
use laravel::model::update;

use crate::models::{Server, ServerPackageRun};
use crate::services::log_files::{self, LogKind};
use crate::services::server::executor::ServerExecutor;

/// Appends `text`, the host's log from byte `from` to `next`; `false` when another copy got there
/// first.
pub async fn copy(run_id: u64, from: i64, next: i64, text: &str) -> laravel::Result<bool> {
    let path = LogKind::PackageRun.path(run_id);
    // Appending before the commit keeps the pieces of two copiers in order.
    db::transaction_with_attempts(1, async |_| {
        let moved = update!(ServerPackageRun::query()
            .filter(ServerPackageRun::id.eq(run_id) & ServerPackageRun::host_offset.eq(from)) {
            host_offset: next,
            log_path: Some(path.as_str()),
        })
        .await?;
        if moved == 0 {
            return Ok(false);
        }
        log_files::append(&path, text).await?;
        Ok(true)
    })
    .await
}

pub struct LogTail {
    run_id: u64,
    stream: Streaming<UnitLogChunk>,
    pending: Pending,
}

impl LogTail {
    /// `None` when there is no link in this process or the host predates the call.
    pub async fn open(server: &Server, run: &ServerPackageRun) -> Option<Self> {
        let request = TailUnitLogRequest {
            unit: run.unit.clone(),
            from: run.host_offset.unsigned_abs(),
        };
        let pending = Pending::new(request.from);
        let stream = ServerExecutor::new(server)
            .ok()?
            .typed(StreamKind::TailUnitLog, |client| async move {
                client.tail_unit_log(request).await
            })
            .await?
            .ok()?;
        Some(Self {
            run_id: run.id,
            stream,
            pending,
        })
    }

    /// Cancel safe.
    pub async fn next(&mut self) -> Result<Option<UnitLogChunk>, Status> {
        self.stream.message().await
    }

    /// Copies what `chunk` adds; `false` when the tail no longer continues the panel's log.
    pub async fn receive(&mut self, chunk: UnitLogChunk) -> laravel::Result<bool> {
        let run = ServerPackageRun::query().find_or_fail(self.run_id).await?;
        let copied = run.host_offset.unsigned_abs();
        let Some((text, next)) = self.pending.take(copied, chunk.offset, &chunk.data) else {
            return Ok(false);
        };
        if !text.is_empty() {
            let next = i64::try_from(next).unwrap_or(i64::MAX);
            copy(self.run_id, run.host_offset, next, &text).await?;
        }
        Ok(true)
    }
}

/// Bytes received and not yet seen copied.
pub(crate) struct Pending {
    bytes: Vec<u8>,
    /// The file position after the last byte received.
    end: u64,
}

impl Pending {
    pub(crate) fn new(from: u64) -> Self {
        Self {
            bytes: Vec::new(),
            end: from,
        }
    }

    /// Adds `data`, found at `offset`, and answers what can follow the first `copied` bytes of the
    /// file with the position it ends at. It is kept until a later call shows it copied.
    pub(crate) fn take(&mut self, copied: u64, offset: u64, data: &[u8]) -> Option<(String, u64)> {
        if offset != self.end {
            return None;
        }
        self.bytes.extend_from_slice(data);
        self.end += data.len() as u64;
        let start = self.end - self.bytes.len() as u64;
        let done = usize::try_from(copied.checked_sub(start)?).unwrap_or(usize::MAX);
        self.bytes.drain(..done.min(self.bytes.len()));
        let start = self.end - self.bytes.len() as u64;
        let keep = whole(&self.bytes);
        let text = String::from_utf8_lossy(&self.bytes[..keep]).into_owned();
        Some((text, start + keep as u64))
    }
}

/// All of `bytes` but a character still missing its end.
pub(super) fn whole(bytes: &[u8]) -> usize {
    let Some(last) = bytes.utf8_chunks().last() else {
        return 0;
    };
    let cut = std::str::from_utf8(last.invalid()).is_err_and(|error| error.error_len().is_none());
    bytes.len() - if cut { last.invalid().len() } else { 0 }
}

#[cfg(test)]
#[path = "package_tail_test.rs"]
mod tests;
