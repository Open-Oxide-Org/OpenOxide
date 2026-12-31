//! Reads a package run's output where the host wrote it, so the panel keeps no copy. The run's
//! panel log holds only the panel's own notes; the positions given to a page count those first
//! and the host's file after them.

use agent_proto::message::StreamKind;
use std::time::Duration;

use agent_proto::Streaming;
use agent_proto::rpc::{TailUnitLogRequest, UNIT_LOG_DIR, UnitLogChunk};
use os::OsCli;
use os::exec::CommandExecutor;

use crate::models::{Server, ServerPackageRun};
use crate::services::log_files::{self, ChunkAt, LogChunk, OLDER_BYTES};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::package_tail::whole;

/// The most the host sends in one piece; a shorter one reached the end of the file.
const PIECE: usize = 64 * 1024;
/// The file is at its end when nothing arrives for this long.
const QUIET: Duration = Duration::from_millis(500);
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// The most a read over a shell brings back.
const SHELL_BYTES: u64 = 4 << 20;

fn path(unit: &str) -> String {
    format!("{UNIT_LOG_DIR}/{unit}.log")
}

async fn open(link: &ServerExecutor, unit: &str, from: u64) -> Option<Streaming<UnitLogChunk>> {
    let request = TailUnitLogRequest {
        unit: unit.to_string(),
        from,
    };
    let call = link.typed(StreamKind::TailUnitLog, |client| async move {
        client.tail_unit_log(request).await
    });
    tokio::time::timeout(READ_TIMEOUT, call).await.ok()??.ok()
}

/// Whether this process holds a link to a host that can follow `unit`'s log.
pub async fn supported(server: &Server, unit: &str) -> bool {
    match ServerExecutor::new(server) {
        Ok(link) => open(&link, unit, 0).await.is_some(),
        Err(_) => false,
    }
}

/// `false` when the host could not be told.
pub async fn delete(server: &Server, unit: &str) -> bool {
    let removal = async {
        let executor = ServerExecutor::new(server)?.direct_script_executor().await?;
        OsCli::new(&executor)
            .file(path(unit))
            .delete()
            .run()
            .await
            .map_err(|error| error.to_string())
    };
    matches!(tokio::time::timeout(Duration::from_secs(5), removal).await, Ok(Ok(_)))
}

pub struct HostLog {
    server: Server,
    unit: String,
    notes: Option<String>,
    shell: Option<CommandExecutor>,
}

impl HostLog {
    pub fn new(server: &Server, run: &ServerPackageRun) -> Self {
        Self {
            server: server.clone(),
            unit: run.unit.clone(),
            notes: run.log_path.clone(),
            shell: None,
        }
    }

    /// A log that is all on the host, with no notes of the panel's before it.
    pub fn whole(server: &Server, unit: &str) -> Self {
        Self {
            server: server.clone(),
            unit: unit.to_string(),
            notes: None,
            shell: None,
        }
    }

    /// Where the panel's notes end and the host's output begins.
    pub async fn notes_size(&self) -> u64 {
        log_files::read_from(self.notes.as_deref(), usize::MAX).await.1 as u64
    }

    /// The host's output from byte `from`, pushed as the file grows.
    pub async fn follow(&self, from: u64) -> Option<Streaming<UnitLogChunk>> {
        let link = ServerExecutor::new(&self.server).ok()?;
        open(&link, &self.unit, from).await
    }

    /// The host's bytes from `from` to `until` or the end, only the last `keep` of them, and the
    /// position they end at. `None` when the host cannot be read.
    pub async fn read(&mut self, from: u64, until: Option<u64>, keep: usize) -> Option<(Vec<u8>, u64)> {
        let (mut window, end) = match self.follow(from).await {
            Some(stream) => gather(stream, from, until, keep).await?,
            None => self.read_over_shell(from, until).await?,
        };
        window.drain(..window.len().saturating_sub(keep));
        // A character still being written waits for the next read.
        let cut = window.len() - whole(&window);
        window.truncate(window.len() - cut);
        Some((window, end - cut as u64))
    }

    /// For an SSH server, or a host whose link is away from this process.
    async fn read_over_shell(&mut self, from: u64, until: Option<u64>) -> Option<(Vec<u8>, u64)> {
        if self.shell.is_none() {
            let link = ServerExecutor::new(&self.server).ok()?;
            self.shell = link.direct_script_executor().await.ok();
        }
        let wanted = until.map_or(SHELL_BYTES, |until| until.saturating_sub(from).min(SHELL_BYTES));
        let output = OsCli::new(self.shell.as_ref()?)
            .file(path(&self.unit))
            .read()
            .from_byte(from)
            .max_bytes(wanted)
            .execute()
            .await
            .ok()?;
        let bytes = output.stdout.into_bytes();
        let end = from + bytes.len() as u64;
        Some((bytes, end))
    }

    async fn host_chunk(&mut self, at: ChunkAt) -> Option<LogChunk> {
        let (window, end, size) = match at {
            ChunkAt::Before { before, .. } => {
                let (start, _, floor) = log_files::bounds(before, at);
                let from = start - u64::from(start > floor);
                let (window, end) = self.read(from, Some(before), usize::MAX).await?;
                (window, end, before)
            }
            ChunkAt::Tail | ChunkAt::From(_) => {
                let keep = usize::try_from(OLDER_BYTES).unwrap_or(usize::MAX) + 1;
                let (window, end) = self.read(0, None, keep).await?;
                (window, end, end)
            }
        };
        let (start, _, floor) = log_files::bounds(size, at);
        let first = end - window.len() as u64;
        let skip = usize::try_from((start - u64::from(start > floor)).saturating_sub(first)).unwrap_or(usize::MAX);
        let bytes = window.get(skip..).unwrap_or_default();
        Some(log_files::piece(bytes, start, floor))
    }

    /// Like [`log_files::chunk`] over the notes followed by the host's file.
    pub async fn chunk(&mut self, at: ChunkAt) -> Option<LogChunk> {
        let noted = self.notes_size().await;
        let shift = |chunk: LogChunk| LogChunk {
            start: chunk.start + noted,
            offset: chunk.offset + noted,
            ..chunk
        };
        match at {
            ChunkAt::Before { before, .. } if before <= noted => {
                Some(log_files::panel_chunk(self.notes.as_deref(), at).await)
            }
            ChunkAt::Before { before, after } => {
                let at = ChunkAt::Before {
                    before: before - noted,
                    after: after.saturating_sub(noted),
                };
                self.host_chunk(at).await.map(shift)
            }
            ChunkAt::From(from) if from >= noted => self.host_chunk(ChunkAt::From(from - noted)).await.map(shift),
            ChunkAt::Tail | ChunkAt::From(_) => {
                let host = self.host_chunk(ChunkAt::Tail).await?;
                if host.start > 0 {
                    return Some(shift(host));
                }
                let notes = log_files::panel_chunk(self.notes.as_deref(), ChunkAt::Tail).await;
                Some(LogChunk {
                    text: notes.text + &host.text,
                    start: notes.start,
                    offset: noted + host.offset,
                })
            }
        }
    }
}

async fn gather(
    mut stream: Streaming<UnitLogChunk>,
    from: u64,
    until: Option<u64>,
    keep: usize,
) -> Option<(Vec<u8>, u64)> {
    let (mut window, mut end) = (Vec::new(), from);
    let deadline = tokio::time::Instant::now() + READ_TIMEOUT;
    while until.is_none_or(|until| end < until) && tokio::time::Instant::now() < deadline {
        let Ok(received) = tokio::time::timeout(QUIET, stream.message()).await else {
            break;
        };
        let Some(chunk) = received.ok()? else {
            break;
        };
        let full = chunk.data.len() >= PIECE;
        end += chunk.data.len() as u64;
        window.extend(chunk.data);
        if window.len() > keep.saturating_add(PIECE) {
            window.drain(..window.len() - keep);
        }
        if !full && until.is_none() {
            break;
        }
    }
    if let Some(until) = until
        && end > until
    {
        window.truncate(
            window
                .len()
                .saturating_sub(usize::try_from(end - until).unwrap_or(usize::MAX)),
        );
        end = until;
    }
    Some((window, end))
}
