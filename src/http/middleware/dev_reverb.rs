//! A `reverb.publish` span around each event Reverb is asked to publish: its name, channels and
//! size, never its payload. It runs in front of Reverb, so no event type needs to know of it.

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use opentelemetry::trace::{SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState};
use serde_json::Value;
use tracing::Instrument;
use tracing::field::Empty;
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// Above what `use_internal_reverb` lets Reverb take, so Reverb's own limit is what refuses.
const MAX_BODY: usize = 16 * 1024 * 1024;

pub async fn dev_reverb(request: Request, next: Next) -> Response {
    let publishes = request.method() == Method::POST
        && request.uri().path().starts_with("/apps/")
        && request.uri().path().ends_with("/events");
    if !publishes {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let event: Value = serde_json::from_slice(&body).unwrap_or_default();
    let channels: Vec<&str> = match event["channels"].as_array() {
        Some(channels) => channels.iter().filter_map(Value::as_str).collect(),
        None => event["channel"].as_str().into_iter().collect(),
    };
    let span = tracing::debug_span!(
        "reverb.publish",
        otel.kind = "server",
        openoxide.event = event["name"].as_str().unwrap_or("?"),
        openoxide.channels = channels.join(","),
        openoxide.bytes = body.len(),
        http.response.status_code = Empty,
    );
    if let Some(parent) = parts
        .headers
        .get("traceparent")
        .and_then(|value| value.to_str().ok())
        .and_then(remote_parent)
    {
        // Fails only when nothing exports this span.
        let _ = span.set_parent(opentelemetry::Context::new().with_remote_span_context(parent));
    }
    let response = next
        .run(Request::from_parts(parts, Body::from(body)))
        .instrument(span.clone())
        .await;
    span.record("http.response.status_code", response.status().as_u16());
    response
}

/// The caller's span, from a W3C `traceparent` header.
fn remote_parent(header: &str) -> Option<SpanContext> {
    let mut parts = header.split('-').skip(1);
    let trace_id = TraceId::from_hex(parts.next()?).ok()?;
    let span_id = SpanId::from_hex(parts.next()?).ok()?;
    let flags = u8::from_str_radix(parts.next()?, 16).ok()?;
    let context = SpanContext::new(trace_id, span_id, TraceFlags::new(flags), true, TraceState::default());
    context.is_valid().then_some(context)
}
