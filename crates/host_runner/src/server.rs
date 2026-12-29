//! Answers the streams a panel opens on the link: one call per stream. A panel that drops its end
//! drops the call here.

use crate::service::{HostService, Out};
use agent_proto::codec::{self, FrameKind};
use agent_proto::message::{Open, StreamKind};
use agent_proto::rpc::*;
use agent_proto::wire::{self, Body, Reply};
use agent_proto::{PROTOCOL_VERSION, Status};
use futures_util::stream;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_stream::{Stream, StreamExt};

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Scripts and the input piped into commands.
const REQUEST_LIMIT: usize = 8 << 20;

type Chunks = Pin<Box<dyn Stream<Item = Result<Vec<u8>, Status>> + Send>>;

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
    match open.stream {
        StreamKind::GetServerMetrics => unary(send, recv, |()| svc.get_server_metrics()).await,
        StreamKind::StreamServerMetrics => {
            streaming(send, recv, |()| svc.stream_server_metrics()).await;
        }
        StreamKind::GetMetricsHistory => unary(send, recv, |r| svc.get_metrics_history(r)).await,
        StreamKind::StreamContainerStats => {
            streaming(send, recv, |r| svc.stream_container_stats(r)).await;
        }
        StreamKind::GetContainerStates => unary(send, recv, |()| svc.get_container_states()).await,
        StreamKind::WatchContainerStates => {
            streaming(send, recv, |()| svc.watch_container_states()).await;
        }
        StreamKind::ExecTask => streaming(send, recv, |r| svc.exec_task(r)).await,
        StreamKind::RunScript => streaming(send, recv, |r| svc.run_script(r)).await,
        StreamKind::AttachExec => streaming(send, recv, |r| svc.attach_exec(r)).await,
        StreamKind::CancelExec => unary(send, recv, |r| svc.cancel_exec(r)).await,
        StreamKind::DbStudio => unary(send, recv, |r| svc.db_studio(r)).await,
        StreamKind::DbInsights => unary(send, recv, |r| svc.db_insights(r)).await,
        StreamKind::Shell => shell(svc, send, recv).await,
        StreamKind::UploadFile => upload(send, recv, |header, data| svc.upload_file(header, data)).await,
        StreamKind::ApplyUpdate => upload(send, recv, |header, data| svc.apply_update(header, data)).await,
        StreamKind::Control | StreamKind::Unknown => {
            fail(send, Status::unimplemented("this host does not know that call")).await;
        }
    }
}

async fn fail(mut send: SendStream, status: Status) {
    let _ = wire::write_item(&mut send, &Reply::<()>::Error(status)).await;
    let _ = send.finish();
}

async fn answer<T: Serialize + Body>(mut send: SendStream, result: Result<T, Status>) {
    let reply = match result {
        Ok(item) => Reply::Item(item),
        Err(status) => Reply::Error(status),
    };
    let _ = wire::write_item(&mut send, &reply).await;
    let _ = send.finish();
}

async fn request<Q: DeserializeOwned + Body>(recv: &mut RecvStream) -> Result<Q, Status> {
    wire::read_item(recv, REQUEST_LIMIT)
        .await
        .map_err(|error| Status::invalid_argument(error.to_string()))
}

async fn unary<Q, R, F>(send: SendStream, mut recv: RecvStream, work: impl FnOnce(Q) -> F)
where
    F: Future<Output = Result<R, Status>>,
    Q: DeserializeOwned + Body,
    R: Serialize + Body,
{
    let gone = send.stopped();
    let result = tokio::select! {
        result = async { work(request(&mut recv).await?).await } => result,
        _ = gone => return,
    };
    answer(send, result).await;
}

async fn streaming<Q, R, F>(send: SendStream, mut recv: RecvStream, work: impl FnOnce(Q) -> F)
where
    F: Future<Output = Result<Out<R>, Status>>,
    Q: DeserializeOwned + Body,
    R: Serialize + Body,
{
    let gone = send.stopped();
    let result = tokio::select! {
        result = async { work(request(&mut recv).await?).await } => result,
        _ = gone => return,
    };
    forward(send, result).await;
}

/// Sends a call's items as they come; dropping the stream, as when the panel hangs up, ends it.
async fn forward<R: Serialize + Body>(mut send: SendStream, result: Result<Out<R>, Status>) {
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
        if wire::write_item(&mut send, &reply).await.is_err() {
            return;
        }
        if last {
            let _ = send.finish();
            return;
        }
    }
}

async fn shell(svc: Arc<HostService>, send: SendStream, mut recv: RecvStream) {
    let open = match wire::read_header::<_, ShellOpen>(&mut recv, REQUEST_LIMIT).await {
        Ok((open, _)) => open,
        Err(error) => return fail(send, Status::invalid_argument(error.to_string())).await,
    };
    // A read is not cancel safe, so it has a task of its own.
    let (input, queued) = tokio::sync::mpsc::channel::<ShellMessage>(1);
    let mut reader = JoinSet::new();
    reader.spawn(async move {
        loop {
            let message = tokio::select! {
                message = wire::read_item::<_, ShellMessage>(&mut recv, REQUEST_LIMIT) => message,
                () = input.closed() => return,
            };
            let Ok(message) = message else { return };
            if input.send(message).await.is_err() {
                return;
            }
        }
    });
    let inbound = tokio_stream::wrappers::ReceiverStream::new(queued);
    let result = svc.shell(open, inbound).await;
    forward(send, result).await;
}

/// The raw bytes that follow an upload's header.
fn chunks(recv: RecvStream) -> Chunks {
    Box::pin(stream::try_unfold(recv, |mut recv| async move {
        match codec::read_frame(&mut recv).await {
            Ok(Some(frame)) if frame.kind == FrameKind::Data => Ok(Some((frame.payload, recv))),
            Ok(None) => Ok(None),
            Ok(Some(_)) => Err(Status::invalid_argument("expected data chunk")),
            Err(error) => Err(Status::unavailable(error.to_string())),
        }
    }))
}

async fn upload<Q, R, F>(send: SendStream, mut recv: RecvStream, work: impl FnOnce(Q, Chunks) -> F)
where
    F: Future<Output = Result<R, Status>>,
    Q: DeserializeOwned,
    R: Serialize + Body,
{
    let header = match wire::read_header::<_, Q>(&mut recv, REQUEST_LIMIT).await {
        Ok((header, _)) => header,
        Err(error) => return fail(send, Status::invalid_argument(error.to_string())).await,
    };
    let gone = send.stopped();
    let result = tokio::select! {
        result = work(header, chunks(recv)) => result,
        _ = gone => return,
    };
    answer(send, result).await;
}
