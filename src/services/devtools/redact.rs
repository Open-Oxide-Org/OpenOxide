//! What of a span or a job may be shown. Attributes are allow-listed: paths, error messages and
//! log lines can carry reset tokens, invitations and other secrets.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::store::SpanKind;

const ALLOWED: &[&str] = &[
    "http.request.method",
    "http.route",
    "http.response.status_code",
    "db.system.name",
    "db.operation.name",
    "db.collection.name",
    "db.query.text",
    "cache.store",
    "cache.key",
    "cache.hit",
    "url",
    "url.full",
    "job",
    "queue",
    "connection",
    "attempt",
    "messaging.message.id",
    "error.type",
    "tick",
    "task",
    "workflow.name",
    "workflow.step",
    "openoxide.op",
    "openoxide.transport",
    "openoxide.path",
    "openoxide.rtt_ms",
    "openoxide.reason",
    "openoxide.call",
    "openoxide.calls",
    "openoxide.server_id",
    "openoxide.outcome",
    "openoxide.exit",
    "openoxide.event",
    "openoxide.channels",
    "openoxide.bytes",
    "openoxide.job.outcome",
];

const MAX_VALUE: usize = 2000;
const REDACTED: &str = ":redacted";

/// The attributes kept of a span, with secrets inside them masked.
pub fn attributes(raw: impl IntoIterator<Item = (String, String)>) -> BTreeMap<String, String> {
    raw.into_iter()
        .filter(|(key, _)| ALLOWED.contains(&key.as_str()))
        .map(|(key, value)| {
            let value = match key.as_str() {
                "db.query.text" => literals(&value),
                "url" | "url.full" => url(&value),
                "cache.key" => mask(&value, &[':', '/', '|', '.']),
                "openoxide.channels" => mask(&value, &['.', ',']),
                _ => value,
            };
            (key, truncate(value))
        })
        .collect()
}

/// What a span is, read from the attributes the framework gives it.
pub fn kind(attributes: &BTreeMap<String, String>, span_kind_is_server: bool) -> SpanKind {
    let has = |key| attributes.contains_key(key);
    if has("openoxide.event") {
        SpanKind::Reverb
    } else if has("openoxide.op") {
        SpanKind::HostOp
    } else if has("db.system.name") {
        SpanKind::Db
    } else if has("cache.store") {
        SpanKind::Cache
    } else if has("http.request.method") && span_kind_is_server {
        SpanKind::Request
    } else if has("http.request.method") {
        SpanKind::Http
    } else if has("job") && has("attempt") {
        SpanKind::Job
    } else if has("tick") {
        SpanKind::Tick
    } else if has("task") {
        SpanKind::Schedule
    } else if has("workflow.name") {
        SpanKind::Workflow
    } else {
        SpanKind::Other
    }
}

fn truncate(mut value: String) -> String {
    if value.len() > MAX_VALUE {
        let end = (0..=MAX_VALUE).rev().find(|end| value.is_char_boundary(*end));
        value.truncate(end.unwrap_or(0));
        value.push('…');
    }
    value
}

/// Long random-looking parts, and addresses.
fn looks_secret(part: &str) -> bool {
    part.contains('@') || part.len() >= 32 || (part.len() >= 16 && part.bytes().any(|byte| byte.is_ascii_digit()))
}

fn mask(value: &str, separators: &[char]) -> String {
    value
        .split_inclusive(separators)
        .map(|piece| {
            let part = piece.trim_end_matches(separators);
            if looks_secret(part) {
                format!("{REDACTED}{}", &piece[part.len()..])
            } else {
                piece.to_string()
            }
        })
        .collect()
}

/// A URL without its credentials, query values and token-like path segments.
fn url(value: &str) -> String {
    let Ok(parsed) = url::Url::parse(value) else {
        return REDACTED.to_string();
    };
    let host = parsed.host_str().unwrap_or_default();
    let port = parsed.port().map(|port| format!(":{port}")).unwrap_or_default();
    // Some services put their token in the path, such as `/bot123:abc/send`.
    let path = mask(parsed.path(), &['/']);
    let names: Vec<String> = parsed.query_pairs().map(|(name, _)| format!("{name}=?")).collect();
    let query = match names.is_empty() {
        true => String::new(),
        false => format!("?{}", names.join("&")),
    };
    format!("{}://{host}{port}{path}{query}", parsed.scheme())
}

/// The framework already replaces literals; this covers SQL it did not rewrite.
fn literals(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut quoted = false;
    for character in sql.chars() {
        if character == '\'' {
            if !quoted {
                out.push('?');
            }
            quoted = !quoted;
        } else if !quoted {
            out.push(character);
        }
    }
    out
}

/// A job's type without its module path.
pub fn short_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// A job's data as field names and types: only numbers and booleans keep their values.
pub fn shape(value: &Value) -> Value {
    shape_to(value, 3)
}

fn shape_to(value: &Value, depth: u8) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::String(text) => Value::String(format!("string, {} B", text.len())),
        Value::Array(items) => Value::String(format!("array of {}", items.len())),
        Value::Object(fields) if depth > 0 => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), shape_to(value, depth - 1)))
                .collect::<Map<_, _>>(),
        ),
        Value::Object(fields) => Value::String(format!("object of {}", fields.len())),
    }
}
