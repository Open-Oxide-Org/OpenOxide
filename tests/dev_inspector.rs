//! The dev inspector: what it keeps, what it never shows, and who may open it.

#![cfg(feature = "devtools")]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use app::jobs::dev_probe::DevProbe;
use app::models::User;
use app::services::devtools::store::{Limits, Quota, Span, SpanKind, Store};
use app::services::devtools::{receiver, redact};
use app::services::server::host_trace::{HostRef, Op, Outcome, Trace, Transport};
use laravel::model::create;
use laravel::testing::prelude::*;
use opentelemetry::trace::TracerProvider;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value};
use opentelemetry_proto::tonic::trace::v1::{self as otlp, ResourceSpans, ScopeSpans};
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{SdkTracerProvider, SpanData, SpanExporter};
use prost::Message;
use serde_json::json;
use tracing_subscriber::layer::SubscriberExt;

fn span(trace: &str, id: &str, parent: Option<&str>, kind: SpanKind) -> Span {
    Span {
        trace_id: trace.into(),
        span_id: id.into(),
        parent_id: parent.map(Into::into),
        name: format!("{kind:?}"),
        kind,
        start_us: 1,
        duration_us: 10,
        error: false,
        attributes: BTreeMap::new(),
    }
}

fn request(trace: &str, method: &str, route: &str) -> Span {
    let mut span = span(trace, "root", None, SpanKind::Request);
    span.attributes = BTreeMap::from([
        ("http.request.method".into(), method.into()),
        ("http.route".into(), route.into()),
    ]);
    span
}

fn small() -> Limits {
    let quota = Quota {
        traces: 3,
        bytes: 1024 * 1024,
    };
    Limits {
        requests: quota,
        jobs: quota,
        ticks: quota,
        other: quota,
    }
}

#[test]
fn a_busy_tick_does_not_push_out_requests() {
    let mut store = Store::new(small());
    store.ingest([request("r1", "GET", "/servers")]);
    for index in 0..50 {
        store.ingest([span(&format!("t{index}"), "root", None, SpanKind::Tick)]);
    }

    assert_eq!(store.len(), 4);
    assert!(store.trace("r1").is_some());
    assert!(store.trace("t49").is_some());
    assert!(store.trace("t0").is_none());
}

#[test]
fn the_byte_quota_holds() {
    let quota = Quota {
        traces: 1000,
        bytes: 4096,
    };
    let mut store = Store::new(Limits {
        requests: quota,
        jobs: quota,
        ticks: quota,
        other: quota,
    });
    for index in 0..100 {
        store.ingest([request(&format!("r{index}"), "GET", "/servers")]);
    }

    assert!(store.bytes() <= 4096, "{}", store.bytes());
    assert!(store.trace("r99").is_some());
}

#[test]
fn a_trace_is_assembled_as_its_spans_arrive() {
    let mut store = Store::default();
    store.ingest([span("a", "child", Some("root"), SpanKind::Db)]);
    let first = store.feed(0, 0);
    assert!(!first.traces[0].complete);

    store.ingest([request("a", "POST", "/services/{id}/deploy")]);
    let next = store.feed(first.epoch, first.cursor);
    assert_eq!(next.traces.len(), 1);
    assert!(next.traces[0].complete);
    assert_eq!(next.traces[0].queries, 1);
    assert_eq!(next.traces[0].kind, SpanKind::Request);
    assert!(next.spans.is_empty(), "the query was sent before");
}

#[test]
fn the_inspectors_own_polling_leaves_nothing_behind() {
    let mut store = Store::default();
    store.ingest([span("poll", "session", Some("root"), SpanKind::Db)]);
    store.ingest([request("poll", "GET", "/dev/inspector/feed")]);
    store.ingest([span("poll", "late", Some("root"), SpanKind::Cache)]);
    assert!(store.is_empty());

    store.ingest([request("probe", "POST", "/dev/inspector/probes")]);
    assert_eq!(store.len(), 1, "a probe is worth seeing");
}

#[test]
fn the_subscriber_lookup_is_not_recorded() {
    let mut store = Store::default();
    let mut lookup = span("lookup", "root", None, SpanKind::Http);
    lookup.attributes = BTreeMap::from([(
        "url.full".into(),
        "http://reverb/apps/app/channels?auth_key=?&auth_signature=?".into(),
    )]);
    store.ingest([lookup]);
    assert!(store.is_empty());
}

#[test]
fn clearing_starts_a_new_epoch() {
    let mut store = Store::default();
    store.ingest([request("a", "GET", "/servers")]);
    let before = store.feed(0, 0);
    store.clear();
    let after = store.feed(before.epoch, before.cursor);
    assert_ne!(before.epoch, after.epoch);
    assert!(after.ids.is_empty());
}

fn pair(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(AnyValue {
            value: Some(any_value::Value::StringValue(value.into())),
        }),
        ..Default::default()
    }
}

#[test]
fn a_reset_token_never_reaches_the_buffer() {
    let token = "8f2c41d9a0b7465e93c1f0aa17d5b2e6";
    let export = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            scope_spans: vec![ScopeSpans {
                spans: vec![otlp::Span {
                    trace_id: vec![1; 16],
                    span_id: vec![2; 8],
                    name: "GET /reset-password/{token}".into(),
                    kind: otlp::span::SpanKind::Server as i32,
                    attributes: vec![
                        pair("http.request.method", "GET"),
                        pair("http.route", "/reset-password/{token}"),
                        pair("url.path", &format!("/reset-password/{token}")),
                        pair("path", &format!("/reset-password/{token}")),
                        pair(
                            "url",
                            &format!("https://u:{token}@api.test/bot{token}/send?key={token}"),
                        ),
                        pair("cache.key", &format!("invitation:{token}")),
                        pair("db.query.text", &format!("select * from t where token = '{token}'")),
                    ],
                    events: vec![otlp::span::Event {
                        name: format!("failed for {token}"),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };

    let mut store = Store::default();
    store.ingest(receiver::decode(&export.encode_to_vec()).unwrap());
    let kept = serde_json::to_string(&store.feed(0, 0)).unwrap();
    let spans = serde_json::to_string(&store.trace(&"01".repeat(16)).unwrap()).unwrap();

    assert!(!kept.contains(token), "{kept}");
    assert!(!spans.contains(token), "{spans}");
    assert!(spans.contains("/reset-password/{token}"));
    assert!(spans.contains("https://api.test/:redacted/send?key=?"), "{spans}");
}

#[test]
fn spans_from_inside_the_quic_stack_are_not_received() {
    let from = |name: &str, target: &str| otlp::Span {
        trace_id: name.as_bytes().repeat(4),
        span_id: vec![2; 8],
        name: name.into(),
        attributes: vec![pair("target", target)],
        ..Default::default()
    };
    let export = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            scope_spans: vec![ScopeSpans {
                spans: vec![
                    from("drive", "noq::connection"),
                    from("send", "noq_proto::connection"),
                    from("pool", "iroh::socket::transports"),
                    from("tick", "laravel::tick"),
                    from("work", "app::jobs"),
                ],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };

    let kept: Vec<String> = receiver::decode(&export.encode_to_vec())
        .unwrap()
        .into_iter()
        .map(|span| span.name)
        .collect();

    assert_eq!(kept, ["tick", "work"]);
}

#[test]
fn job_data_keeps_names_and_types_but_no_strings() {
    let shape = redact::shape(&json!({
        "server_id": 2,
        "force": true,
        "password": "hunter2",
        "nested": { "token": "abc" },
        "list": ["a", "b"],
    }));

    assert_eq!(
        shape,
        json!({
            "server_id": 2,
            "force": true,
            "password": "string, 7 B",
            "nested": { "token": "string, 3 B" },
            "list": "array of 2",
        })
    );
}

#[derive(Clone, Debug, Default)]
struct Captured(Arc<Mutex<Vec<SpanData>>>);

impl SpanExporter for Captured {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        self.0.lock().unwrap().extend(batch);
        Ok(())
    }
}

impl Captured {
    /// Makes this exporter receive the spans of this thread until the guard is dropped.
    fn install(&self) -> (SdkTracerProvider, tracing::subscriber::DefaultGuard) {
        let provider = SdkTracerProvider::builder().with_simple_exporter(self.clone()).build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
        let guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
        (provider, guard)
    }

    fn attribute(&self, span: &str, key: &str) -> Option<String> {
        let spans = self.0.lock().unwrap();
        let found = spans.iter().find(|data| data.name == span)?;
        found
            .attributes
            .iter()
            .find(|pair| pair.key.as_str() == key)
            .map(|pair| pair.value.to_string())
    }
}

/// The `sync` queue of tests runs a job without a worker, which is what says how it ended.
fn with_a_worker() -> Application {
    app::testing::configure()
        .with_env("QUEUE_CONNECTION", "database")
        .create()
}

#[laravel::test(app = with_a_worker)]
async fn a_jobs_span_carries_how_it_ended(app: Application) -> laravel::Result<()> {
    let captured = Captured::default();
    let (_provider, _guard) = captured.install();

    DevProbe { server_id: None }.dispatch().await?;
    app.command("queue:work --stop-when-empty").await.assert_successful();

    let spans = captured.0.lock().unwrap().clone();
    let job = spans
        .iter()
        .find(|data| data.attributes.iter().any(|pair| pair.key.as_str() == "job"))
        .expect("a job span");
    let outcome = captured.attribute(&job.name, "openoxide.job.outcome");
    assert_eq!(outcome.as_deref(), Some("succeeded"), "{:?}", job.attributes);
    Ok(())
}

#[laravel::test]
async fn a_host_operation_is_a_span_with_safe_fields(_app: Application) -> laravel::Result<()> {
    let captured = Captured::default();
    let (_provider, _guard) = captured.install();
    let host = HostRef { server_id: 2 };

    let mut trace = Trace::wire(Transport::AgentTask, Op::Task("RolloutContainer"), host).await;
    trace.set_call("a1b2c3d4e5f6");
    trace.finish(Outcome::Err);

    let field = |key| captured.attribute("RolloutContainer", key);
    assert_eq!(field("openoxide.transport").as_deref(), Some("agent_task"));
    assert_eq!(field("openoxide.outcome").as_deref(), Some("err"));
    assert_eq!(field("openoxide.server_id").as_deref(), Some("2"));
    assert_eq!(field("openoxide.call").as_deref(), Some("a1b2c3d4"));
    Ok(())
}

async fn account(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Dev",
        email: email,
        password: "password123",
    })
    .await
}

#[laravel::test]
async fn only_the_panel_owner_may_open_the_dev_pages(app: Application) -> laravel::Result<()> {
    let owner = account("owner@example.com").await?;
    let member = account("member@example.com").await?;

    for path in [
        "/dev/inspector",
        "/dev/inspector/feed",
        "/dev/inspector/queues",
        "/dev/inspector/agents",
        "/dev/db",
    ] {
        app.get(path).acting_as(&member).await.assert_forbidden();
    }
    app.post("/dev/inspector/probes")
        .acting_as(&member)
        .json(json!({ "probe": "test_job" }))
        .await
        .assert_forbidden();
    app.delete("/dev/inspector/traces")
        .acting_as(&member)
        .await
        .assert_forbidden();
    app.post("/dev/db/query")
        .acting_as(&member)
        .json(json!({ "sql": "select 1" }))
        .await
        .assert_forbidden();
    app.get("/dev/inspector/feed").await.assert_redirect();

    app.get("/dev/inspector").acting_as(&owner).await.assert_ok();
    app.get("/dev/inspector/feed")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("ids", json!([]));
    app.get("/dev/inspector/queues").acting_as(&owner).await.assert_ok();
    Ok(())
}

#[laravel::test]
async fn a_failed_job_is_listed_without_its_strings_and_can_be_forgotten(app: Application) -> laravel::Result<()> {
    let owner = account("owner@example.com").await?;
    let id = "0199f3c2-5b8d-7f3e-9a16-2d4b8e0c7f53";
    let payload = json!({ "job": "Deploy", "data": { "token": "secret-token", "id": 7 } }).to_string();
    laravel::db::table("failed_jobs")
        .insert(laravel::db::values! {
            job_id: id,
            connection: "database",
            queue: "default",
            payload: payload,
            error: "secret-error",
            failed_at: laravel::now(),
        })
        .await?;

    let response = app.get("/dev/inspector/queues").acting_as(&owner).await;
    response
        .assert_ok()
        .assert_json_path("failed.0.data.id", 7)
        .assert_json_path("failed.0.data.token", "string, 12 B")
        .assert_dont_see("secret-token")
        .assert_dont_see("secret-error");

    app.delete(format!("/dev/inspector/queues/failed/{id}"))
        .acting_as(&owner)
        .await
        .assert_ok();
    app.delete(format!("/dev/inspector/queues/failed/{id}"))
        .acting_as(&owner)
        .await
        .assert_not_found();
    Ok(())
}
