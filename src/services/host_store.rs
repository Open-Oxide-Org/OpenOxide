//! Logs the panel composes but keeps on the server they are about. Such a log's `log_path` names
//! the server and the file there, so `log_files` reads, writes and deletes it like any other.
//! Writing needs the agent link in this process; the content never goes through the database.

use agent_proto::message::StreamKind;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use agent_proto::rpc::WriteUnitLogRequest;

use crate::models::Server;
use crate::services::log_files::{ChunkAt, LogChunk, LogKind};
use crate::services::log_watch;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host_log::{self, HostLog};

const SCHEME: &str = "host:";
/// One write carries at most this much.
const PIECE: usize = 256 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const REMEMBERED: usize = 512;

/// What this process last put in a file, so that a rewrite sends only what is new.
#[derive(Clone, Copy, Default)]
struct Written {
    len: u64,
    /// Of the text, when it was written whole.
    hash: Option<u64>,
}

static WRITTEN: LazyLock<Mutex<HashMap<String, Written>>> = LazyLock::new(Mutex::default);

fn hash(text: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

pub struct HostFile<'a> {
    path: &'a str,
    pub server_id: u64,
    unit: String,
    /// The panel path of the same record, which its open pages watch.
    watched: String,
}

pub fn parse(path: &str) -> Option<HostFile<'_>> {
    let mut parts = path.strip_prefix(SCHEME)?.split(':');
    let server_id = parts.next()?.parse().ok()?;
    let (dir, id, nonce) = (parts.next()?, parts.next()?, parts.next()?);
    Some(HostFile {
        path,
        server_id,
        unit: format!("openoxide-log-{dir}-{id}-{nonce}"),
        watched: format!("{dir}/{id}.log"),
    })
}

/// Starts an empty log on `server`; `None` when it has no link here or its agent cannot take one.
pub async fn claim(server: &Server, kind: LogKind, id: u64) -> Option<String> {
    let path = format!("{SCHEME}{}:{}:{id}:{}", server.id, kind.dir(), laravel::str::random(12));
    let file = parse(&path)?;
    file.send(server, Some(0), "").await.ok()?;
    Some(path)
}

impl HostFile<'_> {
    async fn server(&self) -> Option<Server> {
        Server::find(self.server_id).await.ok().flatten()
    }

    async fn send(&self, server: &Server, offset: Option<u64>, data: &str) -> io::Result<()> {
        let request = WriteUnitLogRequest {
            unit: self.unit.clone(),
            offset,
            data: data.to_string(),
            remove: false,
        };
        self.call(server, request).await
    }

    async fn call(&self, server: &Server, request: WriteUnitLogRequest) -> io::Result<()> {
        let link = ServerExecutor::new(server).map_err(io::Error::other)?;
        let call = link.typed(StreamKind::WriteUnitLog, |client| async move {
            client.write_unit_log(request).await
        });
        match tokio::time::timeout(WRITE_TIMEOUT, call).await {
            Ok(Some(Ok(()))) => Ok(()),
            Ok(Some(Err(status))) => Err(io::Error::other(status.message().to_string())),
            Ok(None) => Err(io::Error::other("the host cannot be written from here")),
            Err(_) => Err(io::ErrorKind::TimedOut.into()),
        }
    }

    /// Sends `text` from `offset` in pieces, `None` appending each.
    async fn put(&self, mut offset: Option<u64>, mut text: &str) -> io::Result<()> {
        let server = self.server().await.ok_or(io::ErrorKind::NotFound)?;
        loop {
            let (piece, rest) = text.split_at(text.floor_char_boundary(PIECE));
            self.send(&server, offset, piece).await?;
            if rest.is_empty() {
                return Ok(());
            }
            offset = offset.map(|offset| offset + piece.len() as u64);
            text = rest;
        }
    }

    fn remembered(&self) -> Written {
        let written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
        written.get(self.path).copied().unwrap_or_default()
    }

    fn remember(&self, now: Written) {
        let mut written = WRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
        // Forgetting one only means its next rewrite is sent whole.
        if written.len() >= REMEMBERED {
            written.clear();
        }
        written.insert(self.path.to_string(), now);
    }

    pub fn written(&self) -> u64 {
        self.remembered().len
    }

    /// Replaces the file's contents with `text`.
    pub async fn write(&self, text: &str) -> io::Result<()> {
        let last = self.remembered();
        let kept = usize::try_from(last.len)
            .ok()
            .filter(|len| {
                text.get(..*len)
                    .is_some_and(|head| Some(hash(head.as_bytes())) == last.hash)
            })
            .unwrap_or(0);
        let mut sent = self.put(Some(kept as u64), &text[kept..]).await;
        if sent.is_err() && kept > 0 {
            sent = self.put(Some(0), text).await;
        }
        sent?;
        self.remember(Written {
            len: text.len() as u64,
            hash: Some(hash(text.as_bytes())),
        });
        log_watch::touch(&self.watched).await;
        Ok(())
    }

    pub async fn append(&self, text: &str) -> io::Result<()> {
        self.put(None, text).await?;
        self.remember(Written {
            len: self.written() + text.len() as u64,
            hash: None,
        });
        log_watch::touch(&self.watched).await;
        Ok(())
    }

    /// Whether this process can read the host without opening a connection to it.
    pub async fn linked(&self) -> bool {
        let Some(server) = self.server().await else {
            return false;
        };
        match ServerExecutor::new(&server) {
            Ok(link) => link.agent_client().await.is_some(),
            Err(_) => false,
        }
    }

    pub async fn chunk(&self, at: ChunkAt) -> LogChunk {
        let Some(server) = self.server().await else {
            return LogChunk::default();
        };
        let chunk = HostLog::whole(&server, &self.unit).chunk(at).await;
        chunk.unwrap_or_default()
    }

    async fn bytes_from(&self, from: u64, keep: usize) -> Option<(Vec<u8>, u64)> {
        let server = self.server().await?;
        HostLog::whole(&server, &self.unit).read(from, None, keep).await
    }

    pub async fn read_from(&self, from: usize) -> (String, usize) {
        match self.bytes_from(from as u64, usize::MAX).await {
            Some((bytes, end)) => (
                String::from_utf8_lossy(&bytes).into_owned(),
                usize::try_from(end).unwrap_or(usize::MAX),
            ),
            None => (String::new(), from),
        }
    }

    pub async fn tail(&self, max_bytes: u64) -> String {
        let keep = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        let bytes = self.bytes_from(0, keep).await.map(|(bytes, _)| bytes);
        let text = String::from_utf8_lossy(&bytes.unwrap_or_default()).into_owned();
        text.trim_start_matches(char::REPLACEMENT_CHARACTER).to_string()
    }

    /// `false` when the host could not be told, which leaves the file there.
    pub async fn delete(&self) -> bool {
        WRITTEN.lock().unwrap_or_else(PoisonError::into_inner).remove(self.path);
        let Some(server) = self.server().await else {
            return true;
        };
        let request = WriteUnitLogRequest {
            unit: self.unit.clone(),
            remove: true,
            ..Default::default()
        };
        // Without a link here, such as in a split worker, a shell has to do it.
        self.call(&server, request).await.is_ok() || host_log::delete(&server, &self.unit).await
    }
}
