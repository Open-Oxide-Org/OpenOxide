//! A stream that can be cut from outside, whatever still holds the client built on it.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::oneshot;

/// Closes one link. Dropping it leaves the link alone.
pub struct LinkCut(oneshot::Sender<()>);

impl LinkCut {
    /// Every pending and later read or write on the link fails.
    pub fn sever(self) {
        let _ = self.0.send(());
    }

    /// Whether the link's stream is already gone.
    pub fn is_closed(&self) -> bool {
        self.0.is_closed()
    }
}

pub(crate) struct Severable<S> {
    inner: S,
    cut: Option<oneshot::Receiver<()>>,
    severed: bool,
}

pub(crate) fn severable<S>(inner: S) -> (Severable<S>, LinkCut) {
    let (sender, receiver) = oneshot::channel();
    let stream = Severable {
        inner,
        cut: Some(receiver),
        severed: false,
    };
    (stream, LinkCut(sender))
}

impl<S> Severable<S> {
    /// Polled by every operation, so a cut wakes whichever of them is waiting.
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if let Some(cut) = &mut self.cut
            && let Poll::Ready(result) = Pin::new(cut).poll(cx)
        {
            self.severed = result.is_ok();
            self.cut = None;
        }
        match self.severed {
            true => Err(io::Error::new(io::ErrorKind::ConnectionAborted, "link severed")),
            false => Ok(()),
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Severable<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Severable<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(cx)?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
