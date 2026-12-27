//! The panel as a subscriber of its own Reverb, so what the web pages receive can be relayed to
//! clients that cannot hold a session.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use laravel::config::broadcasting::{Broadcasting, ConnectionConfig};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::services::server::containers::sign;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeedChannel {
    User(u64),
    Server(u64),
}

impl FeedChannel {
    fn name(self) -> String {
        match self {
            Self::User(id) => format!("private-user.{id}"),
            Self::Server(id) => format!("private-servers.{id}"),
        }
    }

    fn parse(name: &str) -> Option<Self> {
        if let Some(id) = name.strip_prefix("private-user.") {
            return id.parse().ok().map(Self::User);
        }
        name.strip_prefix("private-servers.")?.parse().ok().map(Self::Server)
    }
}

/// The broadcasts clients are told about; everything else on the channels is ignored.
#[derive(Clone, Copy, Debug, Deserialize)]
pub enum BroadcastName {
    #[serde(rename = "pusher_internal:subscription_succeeded")]
    Subscribed,
    #[serde(rename = "pusher:ping")]
    Ping,
    #[serde(rename = "dashboard.invalidated")]
    DashboardInvalidated,
    #[serde(rename = "workspace.revoked")]
    WorkspaceRevoked,
    #[serde(rename = "agent.status")]
    AgentStatus,
    #[serde(rename = "agent.metrics")]
    AgentMetrics,
    #[serde(rename = "notification.created")]
    NotificationCreated,
    #[serde(other)]
    Other,
}

pub struct Broadcasted {
    pub channel: FeedChannel,
    pub name: BroadcastName,
    pub data: Value,
}

#[derive(Deserialize)]
struct Frame {
    event: BroadcastName,
    channel: Option<String>,
    /// JSON encoded as a string, per the Pusher protocol.
    data: Option<Value>,
}

impl Frame {
    fn payload(&self) -> Value {
        match &self.data {
            Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_default(),
            other => other.clone().unwrap_or_default(),
        }
    }
}

pub struct ReverbFeed {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    socket_id: String,
    key: String,
    secret: String,
}

impl ReverbFeed {
    /// `None` when broadcasting does not go through Reverb, so there is nothing to listen to.
    pub async fn connect() -> Option<laravel::Result<Self>> {
        let config = laravel::config();
        let broadcasting = config.section::<Broadcasting>();
        let Some(ConnectionConfig::Reverb(reverb)) = broadcasting.connections.get(&broadcasting.default) else {
            return None;
        };
        let url = format!(
            "{}/app/{}?protocol=7",
            reverb.endpoint.trim_end_matches('/').replacen("http", "ws", 1),
            reverb.key
        );

        Some(Self::open(url, reverb.key.clone(), reverb.secret.clone()).await)
    }

    async fn open(url: String, key: String, secret: String) -> laravel::Result<Self> {
        let unreachable = || laravel::abort(502);
        let established = async {
            let (mut socket, _) = connect_async(url).await.ok()?;
            let greeting = socket.next().await?.ok()?;
            let frame: Frame = serde_json::from_str(greeting.to_text().ok()?).ok()?;
            let socket_id = frame.payload()["socket_id"].as_str()?.to_owned();
            Some((socket, socket_id))
        };
        let (socket, socket_id) = tokio::time::timeout(CONNECT_TIMEOUT, established)
            .await
            .ok()
            .flatten()
            .ok_or_else(unreachable)?;

        Ok(Self {
            socket,
            socket_id,
            key,
            secret,
        })
    }

    pub async fn subscribe(&mut self, channel: FeedChannel) -> bool {
        let channel = channel.name();
        let signature = sign(&self.secret, &format!("{}:{channel}", self.socket_id));
        let auth = format!("{}:{signature}", self.key);
        self.send(json!({ "event": "pusher:subscribe", "data": { "channel": channel, "auth": auth } }))
            .await
    }

    /// The next message of a subscribed channel; `None` once Reverb is gone. Cancel safe.
    pub async fn next(&mut self) -> Option<Broadcasted> {
        loop {
            let message = self.socket.next().await?.ok()?;
            let Message::Text(text) = message else {
                continue;
            };
            let Ok(frame) = serde_json::from_str::<Frame>(&text) else {
                continue;
            };
            if matches!(frame.event, BroadcastName::Ping) {
                if !self.send(json!({ "event": "pusher:pong", "data": {} })).await {
                    return None;
                }
                continue;
            }
            if let Some(channel) = frame.channel.as_deref().and_then(FeedChannel::parse) {
                return Some(Broadcasted {
                    channel,
                    name: frame.event,
                    data: frame.payload(),
                });
            }
        }
    }

    async fn send(&mut self, frame: Value) -> bool {
        self.socket.send(Message::text(frame.to_string())).await.is_ok()
    }
}
