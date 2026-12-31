//! A bare OTLP/HTTP listener on loopback. It is outside the framework's kernel, so receiving a span
//! never makes one.

use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::post;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{AnyValue, any_value};
use opentelemetry_proto::tonic::trace::v1::{self as otlp, span, status};
use prost::Message;

use super::store::{Span, SpanKind};
use super::{buffer, redact};

/// Beside Jaeger's 4318, which stays free.
const ADDRESS: &str = "127.0.0.1:4319";
const MAX_BODY: usize = 4 * 1024 * 1024;
/// The QUIC stack opens `debug` spans for every connection and packet it drives, which the framework
/// exports whatever the log level is, and which would push everything else out of the buffer.
const TRANSPORT_CRATES: &[&str] = &["iroh", "noq", "quinn"];

pub fn endpoint() -> String {
    format!("http://{ADDRESS}/v1/traces")
}

/// Binds once per process.
pub async fn ensure_started() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let listener = match tokio::net::TcpListener::bind(ADDRESS).await {
        Ok(listener) => listener,
        Err(error) => {
            STARTED.store(false, Ordering::SeqCst);
            tracing::warn!(%error, "The dev inspector cannot listen on {ADDRESS}");
            return;
        }
    };
    let router = Router::new()
        .route("/v1/traces", post(receive))
        .layer(DefaultBodyLimit::max(MAX_BODY));
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, router).await {
            tracing::warn!(%error, "The dev inspector's receiver stopped");
        }
        STARTED.store(false, Ordering::SeqCst);
    });
}

async fn receive(body: Bytes) -> impl IntoResponse {
    match decode(&body) {
        Ok(spans) => {
            buffer().ingest(spans);
            // An empty `ExportTraceServiceResponse`.
            (StatusCode::OK, [(header::CONTENT_TYPE, "application/x-protobuf")])
        }
        Err(_) => (StatusCode::BAD_REQUEST, [(header::CONTENT_TYPE, "text/plain")]),
    }
}

/// The spans of an export, already redacted.
pub fn decode(body: &[u8]) -> Result<Vec<Span>, prost::DecodeError> {
    let export = ExportTraceServiceRequest::decode(body)?;
    Ok(export
        .resource_spans
        .into_iter()
        .flat_map(|resource| resource.scope_spans)
        .flat_map(|scope| scope.spans)
        .filter(|span| !is_transport_internal(span))
        .map(convert)
        .collect())
}

/// Told by the module that opened the span, which the exporter sends as `target`.
fn is_transport_internal(span: &otlp::Span) -> bool {
    span.attributes
        .iter()
        .filter(|pair| pair.key == "target")
        .filter_map(|pair| match pair.value.as_ref()?.value.as_ref()? {
            any_value::Value::StringValue(target) => target.split([':', '_', '-']).next(),
            _ => None,
        })
        .any(|root| TRANSPORT_CRATES.contains(&root))
}

fn convert(raw: otlp::Span) -> Span {
    let is_server = raw.kind == span::SpanKind::Server as i32;
    let attributes = redact::attributes(
        raw.attributes
            .into_iter()
            .filter_map(|pair| Some((pair.key, text(pair.value?)?))),
    );
    let kind = redact::kind(&attributes, is_server);
    Span {
        trace_id: hex::encode(raw.trace_id),
        span_id: hex::encode(raw.span_id),
        parent_id: (!raw.parent_span_id.is_empty()).then(|| hex::encode(raw.parent_span_id)),
        name: match kind {
            SpanKind::Job => redact::short_name(&raw.name).to_string(),
            // Its path is not kept, as it can hold a token.
            SpanKind::Request if !attributes.contains_key("http.route") => format!("{} (no route)", raw.name),
            _ => raw.name,
        },
        kind,
        start_us: raw.start_time_unix_nano / 1000,
        duration_us: raw.end_time_unix_nano.saturating_sub(raw.start_time_unix_nano) / 1000,
        error: raw
            .status
            .is_some_and(|status| status.code == status::StatusCode::Error as i32),
        attributes,
    }
}

fn text(value: AnyValue) -> Option<String> {
    Some(match value.value? {
        any_value::Value::StringValue(text) => text,
        any_value::Value::BoolValue(flag) => flag.to_string(),
        any_value::Value::IntValue(number) => number.to_string(),
        any_value::Value::DoubleValue(number) => number.to_string(),
        any_value::Value::ArrayValue(array) => array.values.into_iter().filter_map(text).collect::<Vec<_>>().join(","),
        _ => return None,
    })
}
