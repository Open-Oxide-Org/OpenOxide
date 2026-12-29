//! Answers the streams a panel opens on the link: one call per stream. A panel that drops its end
//! drops the call here.

use crate::service::HostService;
use agent_proto::api::{HostCall, dispatch};
use agent_proto::codec::{self, Encoding, FrameKind};
use agent_proto::message::Open;
use agent_proto::wire::{self, Body, Inbound, Out, Reply};
use agent_proto::{PROTOCOL_VERSION, Status};
use futures_util::stream;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_stream::StreamExt;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Scripts and the input piped into commands.
const REQUEST_LIMIT: usize = 8 << 20;

/// Runs calls until the connection ends; dropping this future drops them all.
pub async fn serve(connection: Connection, svc: Arc<HostService>) {
    let mut calls = JoinSet::new();
    loop {
        tokio::select! {
            accepted = connection.accept_bi() => {
                let Ok((send, recv)) = accepted else { break };
                calls.spawn(call(svc.clone(), send, recv));
            }
            Some(_) = calls.join_next() => {}
        }
    }
}

async fn call(svc: Arc<HostService>, send: SendStream, mut recv: RecvStream) {
    let open = tokio::time::timeout(OPEN_TIMEOUT, codec::read_message::<_, Open>(&mut recv)).await;
    let Ok(Ok(open)) = open else { return };
    if open.protocol != PROTOCOL_VERSION {
        return fail(send, Status::failed_precondition("protocol version mismatch")).await;
    }
    let call = Call {
        send,
        recv,
        encoding: open.accept,
    };
    if let Err(Call { send, .. }) = dispatch(open.stream, &*svc, call).await {
        fail(send, Status::unimplemented("this host does not know that call")).await;
    }
}

async fn fail(mut send: SendStream, status: Status) {
    let _ = wire::write_item(&mut send, &Reply::<()>::Error(status)).await;
    let _ = send.finish();
}

async fn answer<T: Serialize + Body>(mut send: SendStream, result: Result<T, Status>, encoding: Encoding) {
    let reply = match result {
        Ok(item) => Reply::Item(item),
        Err(status) => Reply::Error(status),
    };
    let _ = wire::write_item_as(&mut send, &reply, encoding).await;
    let _ = send.finish();
}

async fn request<Q: DeserializeOwned + Body>(recv: &mut RecvStream) -> Result<Q, Status> {
    wire::read_item(recv, REQUEST_LIMIT)
        .await
        .map_err(|error| Status::invalid_argument(error.to_string()))
}

/// The stream of one call.
struct Call {
    send: SendStream,
    recv: RecvStream,
    encoding: Encoding,
}

impl HostCall for Call {
    async fn unary<Q, R, F>(mut self, work: impl FnOnce(Q) -> F + Send)
    where
        Q: DeserializeOwned + Body + Send,
        R: Serialize + Body + Send + Sync,
        F: Future<Output = Result<R, Status>> + Send,
    {
        let gone = self.send.stopped();
        let result = tokio::select! {
            result = async { work(request(&mut self.recv).await?).await } => result,
            _ = gone => return,
        };
        answer(self.send, result, self.encoding).await;
    }

    async fn stream<Q, R, F>(mut self, work: impl FnOnce(Q) -> F + Send)
    where
        Q: DeserializeOwned + Body + Send,
        R: Serialize + Body + Send + Sync,
        F: Future<Output = Result<Out<R>, Status>> + Send,
    {
        let gone = self.send.stopped();
        let result = tokio::select! {
            result = async { work(request(&mut self.recv).await?).await } => result,
            _ = gone => return,
        };
        forward(self.send, result, self.encoding).await;
    }

    async fn upload<Q, R, F>(mut self, work: impl FnOnce(Q, Out<Vec<u8>>) -> F + Send)
    where
        Q: DeserializeOwned + Send,
        R: Serialize + Body + Send + Sync,
        F: Future<Output = Result<R, Status>> + Send,
    {
        let header = match wire::read_header::<_, Q>(&mut self.recv, REQUEST_LIMIT).await {
            Ok((header, _)) => header,
            Err(error) => return fail(self.send, Status::invalid_argument(error.to_string())).await,
        };
        let gone = self.send.stopped();
        let result = tokio::select! {
            result = work(header, chunks(self.recv)) => result,
            _ = gone => return,
        };
        answer(self.send, result, self.encoding).await;
    }

    async fn bidi<Q, T, F>(mut self, work: impl FnOnce(Q, Inbound<T>) -> F + Send)
    where
        Q: DeserializeOwned + Send,
        T: Serialize + DeserializeOwned + Body + Send + Sync + 'static,
        F: Future<Output = Result<Out<T>, Status>> + Send,
    {
        let open = match wire::read_header::<_, Q>(&mut self.recv, REQUEST_LIMIT).await {
            Ok((open, _)) => open,
            Err(error) => return fail(self.send, Status::invalid_argument(error.to_string())).await,
        };
        // A read is not cancel safe, so it has a task of its own.
        let (input, queued) = tokio::sync::mpsc::channel::<T>(1);
        let mut recv = self.recv;
        let mut reader = JoinSet::new();
        reader.spawn(async move {
            loop {
                let message = tokio::select! {
                    message = wire::read_item::<_, T>(&mut recv, REQUEST_LIMIT) => message,
                    () = input.closed() => return,
                };
                let Ok(message) = message else { return };
                if input.send(message).await.is_err() {
                    return;
                }
            }
        });
        let result = work(open, Inbound(queued)).await;
        // Terminal keystrokes gain nothing from deflating.
        forward(self.send, result, Encoding::Identity).await;
    }
}

/// Sends a call's items as they come; dropping the stream, as when the panel hangs up, ends it.
async fn forward<R: Serialize + Body>(mut send: SendStream, result: Result<Out<R>, Status>, encoding: Encoding) {
    let mut items = match result {
        Ok(items) => items,
        Err(status) => return fail(send, status).await,
    };
    if wire::write_item(&mut send, &Reply::<R>::Ready).await.is_err() {
        return;
    }
    let gone = send.stopped();
    tokio::pin!(gone);
    loop {
        let item = tokio::select! {
            item = items.next() => item,
            _ = &mut gone => return,
        };
        let (reply, last) = match item {
            Some(Ok(item)) => (Reply::Item(item), false),
            Some(Err(status)) => (Reply::Error(status), true),
            None => (Reply::End, true),
        };
        if wire::write_item_as(&mut send, &reply, encoding).await.is_err() {
            return;
        }
        if last {
            let _ = send.finish();
            return;
        }
    }
}

/// The raw bytes that follow an upload's header.
fn chunks(recv: RecvStream) -> Out<Vec<u8>> {
    Box::pin(stream::try_unfold(recv, |mut recv| async move {
        match codec::read_frame(&mut recv).await {
            Ok(Some(frame)) if frame.kind == FrameKind::Data => Ok(Some((frame.payload, recv))),
            Ok(None) => Ok(None),
            Ok(Some(_)) => Err(Status::invalid_argument("expected data chunk")),
            Err(error) => Err(Status::unavailable(error.to_string())),
        }
    }))
}
