//! A byte stream over WebSocket binary messages, so the tunnel's mTLS and HTTP/2 pass through HTTP
//! proxies unchanged. Each side supplies its WebSocket library's message type through [`WsFrames`].

use std::io;
use std::marker::PhantomData;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::{Buf, Bytes};
use futures_core::Stream;
use futures_sink::Sink;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// The HTTP route on the panel's own port that accepts tunnels.
pub const AGENT_TUNNEL_PATH: &str = "/agent-tunnel";
/// Largest message either side writes.
const WRITE_CHUNK: usize = 64 * 1024;
/// Largest message either side accepts, so a peer cannot make the other buffer without bound.
pub const MAX_WS_MESSAGE: usize = 4 * WRITE_CHUNK;

pub enum Payload {
    Data(Bytes),
    /// Ping and pong, which the WebSocket library answers itself.
    Control,
    Close,
    /// Anything a tunnel peer never sends.
    Unexpected,
}

pub trait WsFrames {
    type Message;

    fn binary(data: Bytes) -> Self::Message;
    fn payload(message: Self::Message) -> Payload;
}

pub struct WsIo<F, S> {
    socket: S,
    unread: Bytes,
    frames: PhantomData<fn() -> F>,
}

impl<F, S> WsIo<F, S> {
    pub fn new(socket: S) -> Self {
        Self {
            socket,
            unread: Bytes::new(),
            frames: PhantomData,
        }
    }
}

impl<F, S, E> AsyncRead for WsIo<F, S>
where
    F: WsFrames,
    S: Stream<Item = Result<F::Message, E>> + Unpin,
    E: std::error::Error + Send + Sync + 'static,
{
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        while self.unread.is_empty() {
            let Some(message) = ready!(Pin::new(&mut self.socket).poll_next(cx)) else {
                return Poll::Ready(Ok(()));
            };
            match F::payload(message.map_err(io::Error::other)?) {
                Payload::Data(data) => self.unread = data,
                Payload::Control => {}
                Payload::Close => return Poll::Ready(Ok(())),
                Payload::Unexpected => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected WebSocket message on a tunnel",
                    )));
                }
            }
        }
        let take = self.unread.len().min(buf.remaining());
        buf.put_slice(&self.unread[..take]);
        self.unread.advance(take);
        Poll::Ready(Ok(()))
    }
}

impl<F, S, E> AsyncWrite for WsIo<F, S>
where
    F: WsFrames,
    S: Sink<F::Message, Error = E> + Unpin,
    E: std::error::Error + Send + Sync + 'static,
{
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        ready!(Pin::new(&mut self.socket).poll_ready(cx)).map_err(io::Error::other)?;
        let len = buf.len().min(WRITE_CHUNK);
        let message = F::binary(Bytes::copy_from_slice(&buf[..len]));
        Pin::new(&mut self.socket)
            .start_send(message)
            .map_err(io::Error::other)?;
        Poll::Ready(Ok(len))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx).map_err(io::Error::other)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_close(cx).map_err(io::Error::other)
    }
}
