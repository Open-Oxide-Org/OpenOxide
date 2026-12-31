//! The dev inspector: the framework's own spans, received on a loopback port and kept in memory.
//! Compiled only with the `devtools` feature.

pub mod probes;
pub mod queues;
pub mod receiver;
pub mod redact;
pub mod reverb;
pub mod store;

use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use laravel::foundation::ApplicationBuilder;

use crate::http::middleware::dev_reverb;
use store::Store;

const EXPORTER_LOGS_OFF: &str = "opentelemetry_sdk=off,opentelemetry-otlp=off";

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Mutex::default);

/// The buffer the receiver fills and the page reads.
pub fn buffer() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Only the process that serves the web listens; `migrate`, workers and one-off commands do not.
fn serves_web(command: Option<&str>) -> bool {
    matches!(command, None | Some("serve" | "serve:all"))
}

/// Whether spans are sent to this process's own receiver rather than a configured backend.
fn exports_here() -> bool {
    laravel::config().opentelemetry.endpoint.as_deref() == Some(receiver::endpoint().as_str())
}

/// The port may still be held by the process this one replaces.
async fn retry_receiver() {
    loop {
        tokio::time::sleep(Duration::from_secs(10)).await;
        receiver::ensure_started().await;
    }
}

pub fn install(app: ApplicationBuilder) -> ApplicationBuilder {
    app.with_config(|config, env| {
        // A configured backend, such as Jaeger, wins; so does switching the SDK off.
        let disabled = env
            .get::<String>("OTEL_SDK_DISABLED")
            .is_some_and(|value| value == "true");
        if config.app.env.is_local() && config.opentelemetry.endpoint.is_none() && !disabled {
            config.opentelemetry.endpoint = Some(receiver::endpoint());
            // Nothing listens until the web server does, which every `migrate` and worker would report.
            let quiet = format!("{},{EXPORTER_LOGS_OFF}", config.logging.level.as_str());
            if let Ok(level) = quiet.parse() {
                config.logging.level = level;
            }
        }
    })
    // At boot, not from a tick: `serve:all` serves inside a command, where no server tick runs, and
    // spans exported before something listens are lost.
    .booted(|_| async {
        if serves_web(std::env::args().nth(1).as_deref()) && exports_here() {
            receiver::ensure_started().await;
            tokio::spawn(retry_receiver());
        }
    })
    .with_reverb(|reverb, _| {
        reverb.middleware(laravel::http::layer(axum::middleware::from_fn(dev_reverb)));
    })
}
