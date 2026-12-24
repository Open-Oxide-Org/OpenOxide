//! `/agent-tunnel`: the agent tunnel inside a WebSocket on the panel's web port, for hosts whose
//! network only lets HTTPS out. The host's mTLS runs inside it, so a proxy in front of the panel can
//! neither read the link nor pose as a host. No session or cookie is involved.

use std::sync::{Arc, LazyLock};

use agent_grpc::ws::{AGENT_TUNNEL_PATH, MAX_WS_MESSAGE, Payload, WsFrames, WsIo};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use laravel::context::Context;
use tokio::sync::Semaphore;

use super::client_ip;
use crate::config::agent::Agent;
use crate::services::agent::{grpc, mtls};
use crate::services::update;

/// Kept apart from the TCP listener's limit, so junk on the web port cannot starve the primary tunnel.
static HANDSHAKES: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(grpc::MAX_PENDING_HANDSHAKES)));

struct Frames;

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
            Message::Text(_) => Payload::Unexpected,
        }
    }
}

pub async fn agent_tunnel(request: Request, next: Next) -> Response {
    if request.uri().path() != AGENT_TUNNEL_PATH || !laravel::config().section::<Agent>().tunnel_ws {
        return next.run(request).await;
    }
    // Without mTLS the proxy in front could read the bearer token, so there is no route to speak of.
    if !mtls::enabled() {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Browsers always send `Origin`; agents never do.
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // A linked host writes to the database, which an unproven update may still restore.
    if update::store().is_held() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(permit) = HANDSHAKES.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };

    let (mut parts, _) = request.into_parts();
    let upgrade = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(rejection) => return rejection.into_response(),
    };
    let acceptor = match mtls::tunnel_acceptor() {
        Ok(Some(acceptor)) => acceptor,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            tracing::error!(%error, "Could not load the agent CA for a WebSocket tunnel");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    let peer = client_ip().unwrap_or_else(|| "unknown".into());
    let context = Context::current().expect("requests run inside the application");

    upgrade
        .max_message_size(MAX_WS_MESSAGE)
        .max_frame_size(MAX_WS_MESSAGE)
        .on_upgrade(move |socket| {
            context.scope(grpc::serve_link(
                WsIo::<Frames, _>::new(socket),
                peer,
                Some(acceptor),
                permit,
            ))
        })
}
