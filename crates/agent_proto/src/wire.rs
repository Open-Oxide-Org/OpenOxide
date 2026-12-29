//! What travels on an RPC stream after its `Open` frame: items, each a JSON message that may be
//! followed by raw bytes, and replies ending in an explicit `End` so a cut stream is never
//! mistaken for a finished one.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::codec::{self, CodecError, FrameKind};
use crate::status::Status;

/// A message whose bulk bytes are sent raw instead of inside the JSON.
pub trait Body {
    fn body(&self) -> Option<(FrameKind, &[u8])> {
        None
    }

    fn set_body(&mut self, _: FrameKind, _: Vec<u8>) {}
}

impl Body for () {}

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
    match message.body().filter(|(_, bytes)| !bytes.is_empty()) {
        Some((kind, bytes)) => {
            write_header(writer, message, bytes.len() as u64).await?;
            codec::write_chunks(writer, kind, bytes).await
        }
        None => write_header(writer, message, 0).await,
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
