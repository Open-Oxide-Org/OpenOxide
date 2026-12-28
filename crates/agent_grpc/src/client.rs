//! Panel-side connection helpers: turns an accepted tunnel into a gRPC client.

use crate::{AgentServiceClient, TUNNEL_ACK, parse_tunnel_hello};
use hyper_util::rt::TokioIo;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
pub use tonic::Streaming;
use tonic::metadata::MetadataValue;
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Channel, Endpoint, Uri};

use crate::sever::{LinkCut, severable};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HELLO_BYTES: usize = 512;
/// hyper's defaults (2 MB per stream, 5 MB per connection) let three unread streams use up the
/// connection window, which stalls every other call on the link, the heartbeat included.
const STREAM_WINDOW: u32 = 256 * 1024;
const CONNECTION_WINDOW: u32 = 16 * 1024 * 1024;

/// Adds `authorization: Bearer <token>` to every call (no-op without a token).
#[derive(Clone, Debug, Default)]
pub struct Bearer(Option<MetadataValue<tonic::metadata::Ascii>>);

impl Bearer {
    pub fn new(token: Option<&str>) -> Self {
        Self(token.and_then(|t| format!("Bearer {t}").parse().ok()))
    }
}

impl Interceptor for Bearer {
    fn call(&mut self, mut req: tonic::Request<()>) -> Result<tonic::Request<()>, tonic::Status> {
        if let Some(value) = &self.0 {
            req.metadata_mut().insert("authorization", value.clone());
        }
        Ok(req)
    }
}

pub type Client = AgentServiceClient<InterceptedService<Channel, Bearer>>;

/// A dialed-in host that has sent its hello line but has not been answered yet.
pub struct Incoming {
    pub instance_id: String,
    pub token: String,
    /// DNS names on the client certificate the TLS layer verified; empty on plaintext links.
    pub peer_names: Vec<String>,
    stream: Box<dyn Io>,
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// Reads the hello line byte by byte (no buffering past the newline, so no HTTP/2 bytes are lost).
pub async fn read_hello<S>(stream: S) -> std::io::Result<Incoming>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    read_hello_boxed(Box::new(stream)).await
}

async fn read_hello_boxed(mut stream: Box<dyn Io>) -> std::io::Result<Incoming> {
    let read = async {
        let mut line = Vec::with_capacity(128);
        let mut byte = [0u8; 1];
        loop {
            if stream.read(&mut byte).await? == 0 || line.len() >= MAX_HELLO_BYTES {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad tunnel hello"));
            }
            if byte[0] == b'\n' {
                return Ok(line);
            }
            line.push(byte[0]);
        }
    };
    let line = tokio::time::timeout(HELLO_TIMEOUT, read)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "tunnel hello timed out"))??;
    let text = String::from_utf8_lossy(&line);
    let (instance, token) = parse_tunnel_hello(&text)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not a tunnel hello"))?;
    Ok(Incoming {
        instance_id: instance.to_string(),
        token: token.to_string(),
        peer_names: Vec::new(),
        stream,
    })
}

impl Incoming {
    pub async fn reject(mut self, reason: &str) {
        let _ = self.stream.write_all(format!("ERR {reason}\n").as_bytes()).await;
        // A WebSocket link holds writes until flushed.
        let _ = self.stream.flush().await;
    }

    /// Acknowledges the host, then speaks gRPC *to* it over the same socket.
    pub async fn accept(self) -> Result<Client, Box<dyn std::error::Error + Send + Sync>> {
        Ok(self.accept_severable().await?.0)
    }

    /// Like [`Incoming::accept`], also returning the means to close the socket under the client,
    /// which dropping the client cannot do while a clone or an open stream is still around.
    pub async fn accept_severable(mut self) -> Result<(Client, LinkCut), Box<dyn std::error::Error + Send + Sync>> {
        self.stream.write_all(format!("{TUNNEL_ACK}\n").as_bytes()).await?;
        self.stream.flush().await?;
        let (stream, cut) = severable(self.stream);
        let slot = std::sync::Arc::new(Mutex::new(Some(stream)));
        let connector = tower::service_fn(move |_: Uri| {
            let taken = slot.lock().expect("lock").take();
            async move {
                taken
                    .map(TokioIo::new)
                    .ok_or_else(|| std::io::Error::other("tunnel connections are single-use"))
            }
        });
        let channel = Endpoint::from_static("http://tunnel.invalid")
            .http2_keep_alive_interval(crate::KEEPALIVE_INTERVAL)
            .keep_alive_timeout(crate::PANEL_KEEPALIVE_TIMEOUT)
            .keep_alive_while_idle(true)
            .initial_stream_window_size(STREAM_WINDOW)
            .initial_connection_window_size(CONNECTION_WINDOW)
            .connect_with_connector(connector)
            .await?;
        Ok((AgentServiceClient::with_interceptor(channel, Bearer::new(None)), cut))
    }
}
