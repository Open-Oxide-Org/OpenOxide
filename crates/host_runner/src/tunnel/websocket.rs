//! The host's side of the WebSocket tunnel: TCP, TLS to whatever serves the panel's web port, then
//! the upgrade. The panel is only trusted through the mTLS layered on top.

use super::{Io, WsUrl, handshake, public_roots, tcp_connect};
use agent_grpc::ws::{MAX_WS_MESSAGE, Payload, WsFrames, WsIo};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Bytes, Message};
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

pub(super) struct Frames;

impl WsFrames for Frames {
    type Message = Message;

    fn binary(data: Bytes) -> Message {
        Message::Binary(data)
    }

    fn payload(message: Message) -> Payload {
        match message {
            Message::Binary(data) => Payload::Data(data),
            Message::Ping(_) | Message::Pong(_) => Payload::Control,
            Message::Close(_) => Payload::Close,
            _ => Payload::Unexpected,
        }
    }
}

pub(super) async fn connect(url: &WsUrl) -> Result<WsIo<Frames, WebSocketStream<Box<dyn Io>>>, String> {
    let tcp = tcp_connect(&url.address()).await?;
    let stream: Box<dyn Io> = if url.is_secure() {
        Box::new(handshake(tcp, url.host(), public_roots()).await?)
    } else {
        Box::new(tcp)
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE))
        .max_frame_size(Some(MAX_WS_MESSAGE));
    let (socket, _) = client_async_with_config(url.to_string(), stream, Some(config))
        .await
        .map_err(|e| format!("WebSocket upgrade: {e}"))?;
    Ok(WsIo::new(socket))
}
