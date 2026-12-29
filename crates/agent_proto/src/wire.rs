//! What travels on an RPC stream after its `Open` frame: items, each a JSON message that may be
//! followed by raw bytes, and replies ending in an explicit `End` so a cut stream is never
//! mistaken for a finished one.

use futures_core::Stream;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::codec::{self, CodecError, Encoding, FrameKind};
use crate::status::Status;

/// A message whose bulk bytes are sent raw instead of inside the JSON.
pub trait Body {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        None
    }

    fn set_body(&mut self, _: FrameKind, _: Vec<u8>) {}
}

impl Body for () {}

/// The items a host handler sends back.
pub type Out<T> = Pin<Box<dyn Stream<Item = Result<T, Status>> + Send + 'static>>;

/// What the panel sends during a two-way call.
pub struct Inbound<T>(pub mpsc::Receiver<T>);

impl<T> Stream for Inbound<T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.0.poll_recv(cx)
    }
}

#[derive(Deserialize)]
struct Envelope<T> {
    message: T,
    /// Raw bytes that follow, as data frames.
    #[serde(default)]
    bytes: u64,
}

fn is_zero(bytes: &u64) -> bool {
    *bytes == 0
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply<T> {
    /// A streaming call was accepted; items follow.
    Ready,
    Item(T),
    Error(Status),
    End,
}

impl<T: Body> Body for Reply<T> {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        match self {
            Self::Item(item) => item.body(),
            _ => None,
        }
    }

    fn set_body(&mut self, kind: FrameKind, bytes: Vec<u8>) {
        if let Self::Item(item) = self {
            item.set_body(kind, bytes);
        }
    }
}

#[derive(Serialize)]
struct Outgoing<'a, T> {
    message: &'a T,
    #[serde(skip_serializing_if = "is_zero")]
    bytes: u64,
}

/// Writes the message alone, announcing `bytes` raw bytes the caller sends itself.
pub async fn write_header<W, T>(writer: &mut W, message: &T, bytes: u64) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    codec::write_message(writer, &Outgoing { message, bytes }).await
}

pub async fn read_header<R, T>(reader: &mut R, limit: usize) -> Result<(T, u64), CodecError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let envelope: Envelope<T> = codec::read_message_within(reader, limit).await?;
    Ok((envelope.message, envelope.bytes))
}

pub async fn write_item<W, T>(writer: &mut W, message: &T) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
    T: Serialize + Body,
{
    write_item_as(writer, message, Encoding::Identity).await
}

/// [`write_item`] for a reply to a peer that asked for `encoding`.
pub async fn write_item_as<W, T>(writer: &mut W, message: &T, encoding: Encoding) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
    T: Serialize + Body,
{
    let body = message.body().filter(|(_, bytes)| !bytes.is_empty());
    let header = Outgoing {
        message,
        bytes: body.map_or(0, |(_, bytes)| bytes.len() as u64),
    };
    codec::write_message_as(writer, &header, encoding).await?;
    match body {
        Some((kind, bytes)) => codec::write_chunks_as(writer, kind, bytes, encoding).await,
        None => Ok(()),
    }
}

/// `limit` bounds the JSON and the raw bytes alike.
pub async fn read_item<R, T>(reader: &mut R, limit: usize) -> Result<T, CodecError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned + Body,
{
    let (mut message, len) = read_header::<_, T>(reader, limit).await?;
    if len == 0 {
        return Ok(message);
    }
    if len > limit as u64 {
        return Err(CodecError::TooLarge {
            kind: FrameKind::Data,
            len: len as usize,
        });
    }
    let mut bytes = Vec::new();
    let mut kind = FrameKind::Data;
    while (bytes.len() as u64) < len {
        let frame = codec::read_frame(reader).await?.ok_or(CodecError::Closed)?;
        if !matches!(frame.kind, FrameKind::Data | FrameKind::Stderr) {
            return Err(CodecError::UnexpectedKind(frame.kind));
        }
        kind = frame.kind;
        bytes.extend_from_slice(&frame.payload);
    }
    if bytes.len() as u64 != len {
        return Err(CodecError::TooLarge { kind, len: bytes.len() });
    }
    message.set_body(kind, bytes);
    Ok(message)
}
