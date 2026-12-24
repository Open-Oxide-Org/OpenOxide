use std::time::Duration;

use axum::extract::Request;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade, close_code};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use laravel::config::broadcasting::ConnectionConfig;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as Upstream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::CloseFrame as UpstreamClose;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type UpstreamSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Serves Reverb's browser WebSocket (`/app/{key}`) on the panel's own port, so only one port needs
/// to be reachable from outside.
pub async fn reverb_proxy(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !path.starts_with("/app/") || !request.headers().contains_key("upgrade") {
        return next.run(request).await;
    }

    let target = request
        .uri()
        .path_and_query()
        .map_or("/", |target| target.as_str())
        .to_owned();
    let (mut parts, _) = request.into_parts();
    let upgrade =
        match <WebSocketUpgrade as axum::extract::FromRequestParts<()>>::from_request_parts(&mut parts, &()).await {
            Ok(upgrade) => upgrade,
            Err(rejection) => return rejection.into_response(),
        };

    // Reverb is reached before the browser is upgraded, so an outage is a clear 502.
    let url = format!("ws://{}{target}", reverb_address());
    match tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(&url)).await {
        Ok(Ok((reverb, _))) => upgrade.on_upgrade(move |socket| pump(socket, reverb)),
        _ => {
            tracing::warn!(%url, "Could not reach Reverb for a browser connection");
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}

/// The host and port events are published to, so browsers and the server reach the same Reverb.
fn reverb_address() -> String {
    let config = laravel::config();
    config
        .broadcasting
        .connections
        .values()
        .find_map(|connection| match connection {
            ConnectionConfig::Reverb(reverb) => reverb.endpoint.split_once("://"),
            _ => None,
        })
        .map_or_else(
            || format!("127.0.0.1:{}", config.reverb.port),
            |(_, address)| address.trim_end_matches('/').to_owned(),
        )
}

/// Pumps frames between a browser socket and the upstream WebSocket at `url` until either side closes.
pub(super) async fn relay(browser: WebSocket, url: String) {
    relay_to(browser, url, None).await;
}

/// Like [`relay`], offering the upstream WebSocket the given subprotocol.
pub(super) async fn relay_to(browser: WebSocket, url: String, protocol: Option<&str>) {
    let Ok(mut request) = url.into_client_request() else {
        return;
    };
    if let Some(protocol) = protocol.and_then(|protocol| protocol.parse().ok()) {
        request.headers_mut().insert("sec-websocket-protocol", protocol);
    }
    let Ok((upstream, _)) = tokio_tungstenite::connect_async(request).await else {
        tracing::warn!("Could not reach the upstream WebSocket for a browser connection");
        return;
    };
    pump(browser, upstream).await;
}

/// A side that drops without a Close frame is reported to the other as going away.
async fn pump(browser: WebSocket, reverb: UpstreamSocket) {
    let (mut to_browser, mut from_browser) = browser.split();
    let (mut to_reverb, mut from_reverb) = reverb.split();

    let upstream = async {
        while let Some(Ok(message)) = from_reverb.next().await {
            let message = match message {
                Upstream::Text(text) => Message::Text(text.as_str().into()),
                Upstream::Binary(bytes) => Message::Binary(bytes),
                Upstream::Ping(bytes) => Message::Ping(bytes),
                Upstream::Pong(bytes) => Message::Pong(bytes),
                Upstream::Close(frame) => {
                    let frame = frame.map(|frame| CloseFrame {
                        code: u16::from(frame.code),
                        reason: frame.reason.as_str().into(),
                    });
                    let _ = to_browser.send(Message::Close(frame)).await;
                    return;
                }
                Upstream::Frame(_) => continue,
            };
            if to_browser.send(message).await.is_err() {
                return;
            }
        }
        let going_away = CloseFrame {
            code: close_code::AWAY,
            reason: "upstream lost".into(),
        };
        let _ = to_browser.send(Message::Close(Some(going_away))).await;
    };
    let downstream = async {
        while let Some(Ok(message)) = from_browser.next().await {
            let message = match message {
                Message::Text(text) => Upstream::Text(text.as_str().into()),
                Message::Binary(bytes) => Upstream::Binary(bytes),
                Message::Ping(bytes) => Upstream::Ping(bytes),
                Message::Pong(bytes) => Upstream::Pong(bytes),
                Message::Close(frame) => {
                    let frame = frame.map(|frame| UpstreamClose {
                        code: frame.code.into(),
                        reason: frame.reason.as_str().into(),
                    });
                    let _ = to_reverb.send(Upstream::Close(frame)).await;
                    return;
                }
            };
            if to_reverb.send(message).await.is_err() {
                return;
            }
        }
        let going_away = UpstreamClose {
            code: close_code::AWAY.into(),
            reason: "browser lost".into(),
        };
        let _ = to_reverb.send(Upstream::Close(Some(going_away))).await;
    };

    tokio::select! {
        () = upstream => {}
        () = downstream => {}
    }
}
