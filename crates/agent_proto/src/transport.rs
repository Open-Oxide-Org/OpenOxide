//! The host dials the panel; on that connection the panel opens the streams.

use std::net::SocketAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::endpoint::{
    Connection, ConnectionError, Incoming, QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr};

use crate::client::AgentClient;
use crate::codec::{self, CodecError};
use crate::message::{ControlReply, ControlRequest, HostHello, Open, Pong, StreamKind};
use crate::{ALPN, PROTOCOL_VERSION};

pub const RELAY_ENV: &str = "OPENOXIDE_IROH_RELAY";
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a connected peer may take to finish the control stream exchange.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_STREAMS: u32 = 256;
// Ceilings on buffered bytes, not allocations.
const STREAM_WINDOW: u32 = 1 << 20;
const CONNECTION_WINDOW: u32 = 16 << 20;

/// `OPENOXIDE_IROH_RELAY`: `default` (n0's public relays), `disabled` or an `https://` relay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RelayChoice {
    #[default]
    Default,
    Disabled,
    Custom(RelayUrl),
}

impl RelayChoice {
    pub fn from_env() -> Result<Self, TransportError> {
        Self::parse(&std::env::var(RELAY_ENV).unwrap_or_default())
    }

    pub fn parse(value: &str) -> Result<Self, TransportError> {
        let invalid = || TransportError::InvalidRelay(value.to_owned());
        match value.trim() {
            "" | "default" => Ok(Self::Default),
            "disabled" => Ok(Self::Disabled),
            url if url.starts_with("https://") => url.parse().map(Self::Custom).map_err(|_| invalid()),
            _ => Err(invalid()),
        }
    }

    fn mode(&self) -> RelayMode {
        match self {
            Self::Default => RelayMode::Default,
            Self::Disabled => RelayMode::Disabled,
            Self::Custom(url) => RelayMode::custom([url.clone()]),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Network {
    pub relay: RelayChoice,
    /// The one UDP socket to use; `None` takes a random port on every interface.
    pub bind: Option<SocketAddr>,
}

/// How a connection's data travels right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPath {
    Direct(SocketAddr),
    Relay(RelayUrl),
}

impl std::fmt::Display for LinkPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Direct(address) => write!(f, "Direct ({address})"),
            Self::Relay(url) => write!(f, "Relay ({url})"),
        }
    }
}

impl LinkPath {
    /// The path selected for `connection` and its round-trip time, once there is one.
    pub fn selected(connection: &Connection) -> Option<(Self, Duration)> {
        let paths = connection.paths();
        let path = paths.iter().find(|path| path.is_selected())?;
        let via = match path.remote_addr() {
            TransportAddr::Ip(address) => Self::Direct(*address),
            TransportAddr::Relay(url) => Self::Relay(url.clone()),
            _ => return None,
        };
        Some((via, path.rtt()))
    }
}

/// Why a side closed the connection, sent as the QUIC application error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum CloseCode {
    Normal = 0,
    Unauthorized = 1,
    ProtocolError = 2,
    VersionMismatch = 3,
}

impl CloseCode {
    pub fn close(self, connection: &Connection) {
        connection.close(VarInt::from_u32(self as u32), b"");
    }

    fn from_wire(code: u64) -> Option<Self> {
        [
            Self::Normal,
            Self::Unauthorized,
            Self::ProtocolError,
            Self::VersionMismatch,
        ]
        .into_iter()
        .find(|known| *known as u64 == code)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("`{0}` is not `default`, `disabled` or an https:// relay URL")]
    InvalidRelay(String),
    #[error("cannot open the endpoint: {0}")]
    Bind(String),
    #[error("cannot connect: {0}")]
    Connect(String),
    #[error("the peer closed the connection: {0:?}")]
    Closed(CloseCode),
    #[error("connection lost: {0}")]
    Connection(String),
    #[error("endpoint {0} is not paired with this panel")]
    Unauthorized(EndpointId),
    #[error("the peer speaks protocol {0}, this build speaks {PROTOCOL_VERSION}")]
    VersionMismatch(u16),
    #[error("unexpected message on the control stream")]
    Unexpected,
    #[error("the peer did not answer in time")]
    Timeout,
    #[error(transparent)]
    Codec(#[from] CodecError),
}

impl From<ConnectionError> for TransportError {
    fn from(error: ConnectionError) -> Self {
        if let ConnectionError::ApplicationClosed(close) = &error
            && let Some(code) = CloseCode::from_wire(close.error_code.into_inner())
        {
            return Self::Closed(code);
        }
        Self::Connection(error.to_string())
    }
}

fn transport_config() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .keep_alive_interval(KEEPALIVE_INTERVAL)
        .max_idle_timeout(Some(VarInt::from_u32(IDLE_TIMEOUT.as_millis() as u32).into()))
        .max_concurrent_bidi_streams(VarInt::from_u32(MAX_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(VarInt::from_u32(STREAM_WINDOW))
        .receive_window(VarInt::from_u32(CONNECTION_WINDOW))
        .send_window(u64::from(CONNECTION_WINDOW))
        .build()
}

/// No address lookup: nothing is published, addresses travel in the enrollment bundle.
async fn bind(key: SecretKey, network: &Network, alpns: Vec<Vec<u8>>) -> Result<Endpoint, TransportError> {
    let mut builder = Endpoint::builder(presets::Minimal)
        .secret_key(key)
        .alpns(alpns)
        .relay_mode(network.relay.mode())
        .transport_config(transport_config());
    if let Some(address) = network.bind {
        builder = builder
            .clear_ip_transports()
            .bind_addr(address)
            .map_err(|error| TransportError::Bind(error.to_string()))?;
    }
    builder
        .bind()
        .await
        .map_err(|error| TransportError::Bind(error.to_string()))
}

async fn within<T>(future: impl Future<Output = Result<T, TransportError>>) -> Result<T, TransportError> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, future)
        .await
        .map_err(|_| TransportError::Timeout)?
}

#[derive(Debug, Clone)]
pub struct PanelListener {
    endpoint: Endpoint,
}

impl PanelListener {
    pub async fn bind(key: SecretKey, network: &Network) -> Result<Self, TransportError> {
        let endpoint = bind(key, network, vec![ALPN.to_vec()]).await?;
        Ok(Self { endpoint })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// The next connection attempt, or `None` once closed. Hand it to [`PanelListener::handshake`]
    /// on its own task so one slow peer does not hold up the others.
    pub async fn accept(&self) -> Option<Incoming> {
        self.endpoint.accept().await
    }

    /// Asks `authorize` what the peer's `EndpointId` stands for, then opens the control stream.
    pub async fn handshake<T, F>(
        incoming: Incoming,
        authorize: impl FnOnce(EndpointId) -> F,
    ) -> Result<(HostSession, T), TransportError>
    where
        F: Future<Output = Option<T>>,
    {
        within(async {
            let connection = incoming
                .await
                .map_err(|error| TransportError::Connect(error.to_string()))?;
            let id = connection.remote_id();
            let Some(peer) = authorize(id).await else {
                CloseCode::Unauthorized.close(&connection);
                return Err(TransportError::Unauthorized(id));
            };
            Ok((HostSession::open(connection).await?, peer))
        })
        .await
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

/// The panel's view of one connected host.
#[derive(Debug)]
pub struct HostSession {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
    hello: HostHello,
    seq: u64,
}

impl HostSession {
    async fn open(connection: Connection) -> Result<Self, TransportError> {
        let (mut send, mut recv) = connection.open_bi().await?;
        send.set_priority(1).ok();
        let open = Open {
            protocol: PROTOCOL_VERSION,
            stream: StreamKind::Control,
            accept: Default::default(),
        };
        codec::write_message(&mut send, &open).await?;
        let hello = match codec::read_message(&mut recv).await {
            Ok(ControlReply::Hello(hello)) => hello,
            reply => {
                CloseCode::ProtocolError.close(&connection);
                reply?;
                return Err(TransportError::Unexpected);
            }
        };
        if hello.protocol != PROTOCOL_VERSION {
            CloseCode::VersionMismatch.close(&connection);
            return Err(TransportError::VersionMismatch(hello.protocol));
        }
        Ok(Self {
            connection,
            send,
            recv,
            hello,
            seq: 0,
        })
    }

    pub fn id(&self) -> EndpointId {
        self.connection.remote_id()
    }

    pub fn hello(&self) -> &HostHello {
        &self.hello
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// A handle that opens streams towards this host, independent of the control stream.
    pub fn client(&self) -> AgentClient {
        AgentClient::new(self.connection.clone(), self.hello.clone())
    }

    /// Any failure closes the connection, as the control stream can no longer be trusted.
    pub async fn ping(&mut self) -> Result<Pong, TransportError> {
        self.seq += 1;
        let seq = self.seq;
        let answer = within(async {
            codec::write_message(&mut self.send, &ControlRequest::Ping { seq }).await?;
            match codec::read_message(&mut self.recv).await? {
                ControlReply::Pong(pong) if pong.seq == seq => Ok(pong),
                _ => Err(TransportError::Unexpected),
            }
        })
        .await;
        answer.map_err(|error| match self.connection.close_reason() {
            Some(reason) => reason.into(),
            None => {
                CloseCode::ProtocolError.close(&self.connection);
                error
            }
        })
    }

    pub fn close(&self) {
        CloseCode::Normal.close(&self.connection);
    }
}

#[derive(Debug, Clone)]
pub struct HostDialer {
    endpoint: Endpoint,
}

impl HostDialer {
    pub async fn bind(key: SecretKey, network: &Network) -> Result<Self, TransportError> {
        let endpoint = bind(key, network, Vec::new()).await?;
        Ok(Self { endpoint })
    }

    pub fn id(&self) -> EndpointId {
        self.endpoint.id()
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Connects to `panel`, whose id the TLS handshake proves, and answers its control stream.
    pub async fn dial(&self, panel: EndpointAddr, hello: HostHello) -> Result<PanelSession, TransportError> {
        let connection = self
            .endpoint
            .connect(panel, ALPN)
            .await
            .map_err(|error| TransportError::Connect(error.to_string()))?;
        within(PanelSession::accept(connection, hello)).await
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

/// The host's view of its panel.
#[derive(Debug)]
pub struct PanelSession {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
    instance_id: String,
}

impl PanelSession {
    async fn accept(connection: Connection, hello: HostHello) -> Result<Self, TransportError> {
        let (mut send, mut recv) = connection.accept_bi().await?;
        send.set_priority(1).ok();
        let open: Open = codec::read_message(&mut recv).await?;
        if open.protocol != PROTOCOL_VERSION {
            CloseCode::VersionMismatch.close(&connection);
            return Err(TransportError::VersionMismatch(open.protocol));
        }
        let instance_id = hello.instance_id.clone();
        codec::write_message(&mut send, &ControlReply::Hello(hello)).await?;
        Ok(Self {
            connection,
            send,
            recv,
            instance_id,
        })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Answers pings until the connection ends, and returns why it ended.
    pub async fn serve_control(mut self) -> TransportError {
        loop {
            if let Err(error) = self.answer().await {
                return match self.connection.close_reason() {
                    Some(reason) => reason.into(),
                    None => {
                        CloseCode::ProtocolError.close(&self.connection);
                        error
                    }
                };
            }
        }
    }

    async fn answer(&mut self) -> Result<(), TransportError> {
        let ControlRequest::Ping { seq } = codec::read_message(&mut self.recv).await?;
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        let pong = Pong {
            seq,
            timestamp,
            instance_id: self.instance_id.clone(),
        };
        codec::write_message(&mut self.send, &ControlReply::Pong(pong)).await?;
        Ok(())
    }
}
