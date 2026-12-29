//! `[u8 kind][u32 len, big endian][payload]`. Control payloads are JSON; data payloads are raw bytes.

use std::io;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const HEADER_LEN: usize = 5;
pub const MAX_FRAME_LEN: usize = 1 << 20;
pub const MAX_DATA_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Control = 1,
    /// Terminal bytes, exec stdin or stdout, file contents.
    Data = 2,
    Stderr = 3,
    /// The start of a control message too large for one frame; a `Control` frame ends it.
    Part = 4,
}

impl FrameKind {
    pub fn max_len(self) -> usize {
        match self {
            Self::Control | Self::Part => MAX_FRAME_LEN,
            Self::Data | Self::Stderr => MAX_DATA_CHUNK,
        }
    }
}

impl TryFrom<u8> for FrameKind {
    type Error = CodecError;

    fn try_from(byte: u8) -> Result<Self, CodecError> {
        match byte {
            1 => Ok(Self::Control),
            2 => Ok(Self::Data),
            3 => Ok(Self::Stderr),
            4 => Ok(Self::Part),
            other => Err(CodecError::UnknownKind(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub payload: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("unknown frame kind {0}")]
    UnknownKind(u8),
    #[error("{kind:?} frame of {len} bytes is over the limit")]
    TooLarge { kind: FrameKind, len: usize },
    #[error("expected a control frame, got {0:?}")]
    UnexpectedKind(FrameKind),
    #[error("the stream ended")]
    Closed,
    #[error("invalid control message: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
}

pub async fn write_frame<W>(writer: &mut W, kind: FrameKind, payload: &[u8]) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
{
    let len = payload.len();
    if len > kind.max_len() {
        return Err(CodecError::TooLarge { kind, len });
    }
    let mut header = [0; HEADER_LEN];
    header[0] = kind as u8;
    header[1..].copy_from_slice(&(len as u32).to_be_bytes());
    writer.write_all(&header).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Writes raw bytes as as many data frames as they need.
pub async fn write_chunks<W>(writer: &mut W, kind: FrameKind, bytes: &[u8]) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
{
    for chunk in bytes.chunks(kind.max_len()) {
        write_frame(writer, kind, chunk).await?;
    }
    Ok(())
}

/// `None` when the stream ends between frames. The length is checked before anything is allocated.
/// Not cancel safe: a dropped read loses its place in the stream.
pub async fn read_frame<R>(reader: &mut R) -> Result<Option<Frame>, CodecError>
where
    R: AsyncRead + Unpin,
{
    let mut header = [0; HEADER_LEN];
    if reader.read(&mut header[..1]).await? == 0 {
        return Ok(None);
    }
    reader.read_exact(&mut header[1..]).await?;
    let kind = FrameKind::try_from(header[0])?;
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > kind.max_len() {
        return Err(CodecError::TooLarge { kind, len });
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(Frame { kind, payload }))
}

/// The largest message a reader accepts unless it names its own limit.
pub const MAX_MESSAGE_LEN: usize = 4 << 20;

pub async fn write_message<W, T>(writer: &mut W, message: &T) -> Result<(), CodecError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let bytes = serde_json::to_vec(message)?;
    let mut chunks = bytes.chunks(MAX_FRAME_LEN).peekable();
    while let Some(chunk) = chunks.next() {
        let kind = match chunks.peek() {
            Some(_) => FrameKind::Part,
            None => FrameKind::Control,
        };
        write_frame(writer, kind, chunk).await?;
    }
    Ok(())
}

/// The next frame, which has to be a control message.
pub async fn read_message<R, T>(reader: &mut R) -> Result<T, CodecError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    read_message_within(reader, MAX_MESSAGE_LEN).await
}

/// [`read_message`] for a message of at most `limit` bytes.
pub async fn read_message_within<R, T>(reader: &mut R, limit: usize) -> Result<T, CodecError>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut bytes = Vec::new();
    loop {
        let frame = read_frame(reader).await?.ok_or(CodecError::Closed)?;
        let kind = frame.kind;
        if !matches!(kind, FrameKind::Control | FrameKind::Part) {
            return Err(CodecError::UnexpectedKind(kind));
        }
        let len = bytes.len() + frame.payload.len();
        if len > limit {
            return Err(CodecError::TooLarge { kind, len });
        }
        if bytes.is_empty() {
            bytes = frame.payload;
        } else {
            bytes.extend_from_slice(&frame.payload);
        }
        if kind == FrameKind::Control {
            return Ok(serde_json::from_slice(&bytes)?);
        }
    }
}
