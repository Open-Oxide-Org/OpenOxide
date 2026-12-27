use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::limit::RateLimiter;
use crate::message::{Message, Outcome, OutcomeStatus, Platform, SendResponse};
use crate::sender::{SendError, Sender};

pub const MAX_BATCH: usize = 100;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const CONCURRENT_SENDS: usize = 10;

pub struct Relay {
    pub fcm: Option<Arc<dyn Sender>>,
    pub apns: Option<Arc<dyn Sender>>,
    /// Without one the relay is open to anyone, limited only by rate.
    pub auth_token: Option<String>,
    pub limiter: RateLimiter,
    /// Read the client address from `X-Forwarded-For`; only safe behind a proxy that sets it.
    pub trust_proxy: bool,
}

/// Serve with `into_make_service_with_connect_info::<SocketAddr>()`.
pub fn router(relay: Relay) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/send", post(send))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(Arc::new(relay))
}

async fn health(State(relay): State<Arc<Relay>>) -> Json<Value> {
    Json(json!({ "status": "ok", "fcm": relay.fcm.is_some(), "apns": relay.apns.is_some() }))
}

async fn send(
    State(relay): State<Arc<Relay>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let client = client_address(&relay, peer, &headers);
    if !relay.limiter.allow(client, 1) {
        return refuse(StatusCode::TOO_MANY_REQUESTS, "too many requests");
    }
    if !authorized(&relay, &headers) {
        return refuse(StatusCode::UNAUTHORIZED, "missing or wrong bearer token");
    }
    let messages = match parse(&body) {
        Ok(messages) => messages,
        Err(reason) => return refuse(StatusCode::UNPROCESSABLE_ENTITY, reason),
    };
    let further = u32::try_from(messages.len().saturating_sub(1)).unwrap_or(u32::MAX);
    if !relay.limiter.allow(client, further) {
        return refuse(StatusCode::TOO_MANY_REQUESTS, "too many messages");
    }

    let results: Vec<Outcome> = stream::iter(messages.into_iter().enumerate())
        .map(|(index, message)| deliver(&relay, index, message))
        .buffered(CONCURRENT_SENDS)
        .collect()
        .await;
    let all = |status| results.iter().all(|outcome| outcome.status == status);
    let status = if all(OutcomeStatus::NotConfigured) {
        StatusCode::SERVICE_UNAVAILABLE
    } else if all(OutcomeStatus::Invalid) {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::OK
    };

    (status, Json(SendResponse { results })).into_response()
}

/// One message, or `{ "messages": [...] }`.
fn parse(body: &[u8]) -> Result<Vec<Message>, &'static str> {
    #[derive(Deserialize)]
    struct Batch {
        messages: Vec<Message>,
    }

    // Parser errors quote the input, so none of them are passed on.
    let value: Value = serde_json::from_slice(body).map_err(|_| "the body is not JSON")?;
    let messages = if value.get("messages").is_some() {
        serde_json::from_value::<Batch>(value).map(|batch| batch.messages)
    } else {
        serde_json::from_value::<Message>(value).map(|message| vec![message])
    }
    .map_err(|_| "each message needs platform (fcm or apns), token, title and body")?;
    if messages.is_empty() || messages.len() > MAX_BATCH {
        return Err("send between 1 and 100 messages");
    }

    Ok(messages)
}

async fn deliver(relay: &Relay, index: usize, message: Message) -> Outcome {
    let (status, error) = match message.validate() {
        Err(reason) => (OutcomeStatus::Invalid, Some(reason.to_string())),
        Ok(()) => {
            let sender = match message.platform {
                Platform::Fcm => &relay.fcm,
                Platform::Apns => &relay.apns,
            };
            let sent = match sender {
                Some(sender) => sender.send(&message).await,
                None => Err(SendError::NotConfigured),
            };
            match sent {
                Ok(()) => (OutcomeStatus::Sent, None),
                Err(SendError::InvalidToken) => (OutcomeStatus::InvalidToken, None),
                Err(SendError::NotConfigured) => (
                    OutcomeStatus::NotConfigured,
                    Some("this platform has no credentials on the relay".to_string()),
                ),
                Err(SendError::Failed(reason)) => (OutcomeStatus::Failed, Some(reason)),
            }
        }
    };

    Outcome {
        index,
        status,
        success: status == OutcomeStatus::Sent,
        invalid_token: status == OutcomeStatus::InvalidToken,
        error,
    }
}

fn client_address(relay: &Relay, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let forwarded = relay.trust_proxy.then(|| {
        headers
            .get("x-forwarded-for")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.rsplit(',').next())
            .and_then(|value| value.trim().parse().ok())
    });

    forwarded.flatten().unwrap_or(peer.ip())
}

fn authorized(relay: &Relay, headers: &HeaderMap) -> bool {
    let Some(expected) = &relay.auth_token else {
        return true;
    };

    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|given| given.as_bytes().ct_eq(expected.as_bytes()).into())
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
