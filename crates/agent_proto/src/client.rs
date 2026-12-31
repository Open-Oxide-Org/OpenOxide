//! The panel's calls on a connected host: one bidirectional stream each. Dropping a call, or its
//! `Streaming`, stops the stream, which cancels the work on the host.

use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::codec::{self, FrameKind, MAX_MESSAGE_LEN};
use crate::message::{Capability, Encoding, HostHello, Open, StreamKind};
use crate::status::{Code, Status};
use crate::transport::{CloseCode, LinkPath};
use crate::wire::{self, Body, Reply};
use crate::{EndpointId, PROTOCOL_VERSION};

#[derive(Debug, Clone)]
pub struct AgentClient {
    connection: Connection,
    hello: Arc<HostHello>,
}

fn lost(error: impl std::fmt::Display) -> Status {
    Status::unavailable(format!("the host link failed: {error}"))
}

impl AgentClient {
    pub(crate) fn new(connection: Connection, hello: HostHello) -> Self {
        Self {
            connection,
            hello: Arc::new(hello),
        }
    }

    pub fn hello(&self) -> &HostHello {
        &self.hello
    }

    pub fn has(&self, capability: Capability) -> bool {
        self.hello.capabilities.contains(&capability)
    }

    /// The path the link's data takes right now, and its round-trip time.
    pub fn path(&self) -> Option<(LinkPath, Duration)> {
        LinkPath::selected(&self.connection)
    }

    pub fn id(&self) -> EndpointId {
        self.connection.remote_id()
    }

    /// Closes the whole connection, ending every call on it.
    pub fn close(&self, code: CloseCode) {
        code.close(&self.connection);
    }

    pub fn is_closed(&self) -> bool {
        self.connection.close_reason().is_some()
    }

    async fn open(&self, stream: StreamKind) -> Result<(SendStream, RecvStream), Status> {
        let (mut send, recv) = self.connection.open_bi().await.map_err(lost)?;
        let open = Open {
            protocol: PROTOCOL_VERSION,
            stream,
            accept: Encoding::Deflate,
        };
        codec::write_message(&mut send, &open).await.map_err(lost)?;
        Ok((send, recv))
    }

    /// Sends the request and nothing more.
    async fn request<Q: Serialize + Body>(&self, stream: StreamKind, request: &Q) -> Result<RecvStream, Status> {
        let (mut send, recv) = self.open(stream).await?;
        // A host that already refused stops reading; its reply says why.
        let _ = wire::write_item(&mut send, request).await;
        let _ = send.finish();
        Ok(recv)
    }

    pub(crate) async fn unary<Q, R>(&self, stream: StreamKind, request: &Q, limit: usize) -> Result<R, Status>
    where
        Q: Serialize + Body,
        R: DeserializeOwned + Body,
    {
        let mut recv = self.request(stream, request).await?;
        answer(&mut recv, limit).await
    }

    pub(crate) async fn streaming<Q, R>(&self, stream: StreamKind, request: &Q) -> Result<Streaming<R>, Status>
    where
        Q: Serialize + Body,
        R: DeserializeOwned + Body + Send + 'static,
    {
        let recv = self.request(stream, request).await?;
        Streaming::accepted(recv, None).await
    }

    /// `input` is sent until it closes or the returned stream is dropped.
    pub(crate) async fn bidi<Q, T>(
        &self,
        stream: StreamKind,
        open: &Q,
        mut input: mpsc::Receiver<T>,
    ) -> Result<Streaming<T>, Status>
    where
        Q: Serialize,
        T: Serialize + DeserializeOwned + Body + Send + Sync + 'static,
    {
        let (mut send, recv) = self.open(stream).await?;
        wire::write_header(&mut send, open, 0).await.map_err(lost)?;
        let pump = tokio::spawn(async move {
            while let Some(message) = input.recv().await {
                if wire::write_item(&mut send, &message).await.is_err() {
                    return;
                }
            }
            let _ = send.finish();
        });
        Streaming::accepted(recv, Some(pump)).await
    }

    pub(crate) async fn upload<Q, R>(&self, stream: StreamKind, header: &Q, bytes: &[u8]) -> Result<R, Status>
    where
        Q: Serialize,
        R: DeserializeOwned + Body,
    {
        let (mut send, mut recv) = self.open(stream).await?;
        // A refusal stops the upload; the reply still arrives.
        if wire::write_header(&mut send, header, bytes.len() as u64).await.is_ok() {
            let _ = codec::write_chunks(&mut send, FrameKind::Data, bytes).await;
        }
        let _ = send.finish();
        answer(&mut recv, MAX_MESSAGE_LEN).await
    }
}

async fn answer<R: DeserializeOwned + Body>(recv: &mut RecvStream, limit: usize) -> Result<R, Status> {
    match wire::read_item::<_, Reply<R>>(recv, limit).await.map_err(lost)? {
        Reply::Item(item) => Ok(item),
        Reply::Error(status) => Err(status),
        Reply::Ready | Reply::End => Err(Status::new(Code::Internal, "unexpected reply from the host")),
    }
}

/// The items of one streaming call. A task does the reading, so [`message`](Self::message) may be
/// raced against timers; dropping this stops it, and with it the call.
pub struct Streaming<T> {
    items: mpsc::Receiver<Result<Option<T>, Status>>,
    reader: JoinHandle<()>,
    pump: Option<JoinHandle<()>>,
    done: bool,
}

impl<T: DeserializeOwned + Body + Send + 'static> Streaming<T> {
    async fn accepted(mut recv: RecvStream, pump: Option<JoinHandle<()>>) -> Result<Self, Status> {
        let accepted = match wire::read_item::<_, Reply<T>>(&mut recv, MAX_MESSAGE_LEN).await {
            Ok(Reply::Ready) => Ok(()),
            Ok(Reply::Error(status)) => Err(status),
            Ok(Reply::Item(_) | Reply::End) => Err(Status::internal("unexpected reply from the host")),
            Err(error) => Err(lost(error)),
        };
        if let Err(status) = accepted {
            if let Some(pump) = pump {
                pump.abort();
            }
            return Err(status);
        }
        let (sender, items) = mpsc::channel(1);
        let reader = tokio::spawn(async move {
            loop {
                let item = match wire::read_item::<_, Reply<T>>(&mut recv, MAX_MESSAGE_LEN).await {
                    Ok(Reply::Item(item)) => Ok(Some(item)),
                    Ok(Reply::Error(status)) => Err(status),
                    Ok(Reply::End) => Ok(None),
                    Ok(Reply::Ready) => Err(Status::internal("unexpected reply from the host")),
                    Err(error) => Err(lost(error)),
                };
                let last = !matches!(item, Ok(Some(_)));
                if sender.send(item).await.is_err() || last {
                    return;
                }
            }
        });
        Ok(Self {
            items,
            reader,
            pump,
            done: false,
        })
    }

    /// The next item; `None` once the host finished. Cancel safe.
    pub async fn message(&mut self) -> Result<Option<T>, Status> {
        if self.done {
            return Ok(None);
        }
        let item = self.items.recv().await.unwrap_or_else(|| Err(lost("the stream ended")));
        self.done = !matches!(item, Ok(Some(_)));
        item
    }
}

impl<T> std::fmt::Debug for Streaming<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streaming")
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl<T> futures_core::Stream for Streaming<T> {
    type Item = Result<T, Status>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        let item = std::task::ready!(self.items.poll_recv(cx)).unwrap_or_else(|| Err(lost("the stream ended")));
        self.done = !matches!(item, Ok(Some(_)));
        Poll::Ready(item.transpose())
    }
}

impl<T> Drop for Streaming<T> {
    fn drop(&mut self) {
        self.reader.abort();
        if let Some(pump) = self.pump.take() {
            pump.abort();
        }
    }
}
