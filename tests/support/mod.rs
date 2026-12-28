//! Shared harness: a real in-process `openoxide-host` that dials the panel's tunnel listener.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use app::models::Server;
use app::services::agent::grpc;
use host_runner::capabilities::exec::Policy;
use host_runner::metrics_store::MetricsStore;
use host_runner::service::{HostConfig, HostService};
use host_runner::tunnel::{self, TunnelConfig, TunnelMtls};
use laravel::context::Context;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for: {what}");
}

/// Opens the panel's tunnel listener, as a web process does on `OPENOXIDE_TUNNEL_LISTEN`.
pub async fn tunnel_listener() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(grpc::serve_tunnels(listener)));
    address
}

/// Starts a host on its own runtime (as a separate machine would); sending on the returned
/// channel — or dropping it — powers it off.
pub fn spawn_host(panel_addr: String, token: String, instance: &str, config: HostConfig) -> oneshot::Sender<()> {
    spawn_host_with(panel_addr, token, instance, config, None)
}

/// Like [`spawn_host`], dialing over TLS pinned to a private CA when `mtls` is given.
pub fn spawn_host_with(
    panel_addr: String,
    token: String,
    instance: &str,
    config: HostConfig,
    mtls: Option<TunnelMtls>,
) -> oneshot::Sender<()> {
    spawn(panel_addr, token, instance, config, mtls, None)
}

/// Like [`spawn_host`], for a host that keeps its own metrics history in `metrics`.
pub fn spawn_host_with_history(
    panel_addr: String,
    token: String,
    instance: &str,
    metrics: Arc<MetricsStore>,
) -> oneshot::Sender<()> {
    spawn(panel_addr, token, instance, HostConfig::default(), None, Some(metrics))
}

fn spawn(
    panel_addr: String,
    token: String,
    instance: &str,
    config: HostConfig,
    mtls: Option<TunnelMtls>,
    metrics: Option<Arc<MetricsStore>>,
) -> oneshot::Sender<()> {
    let config = HostConfig {
        instance_id: instance.to_string(),
        ..config
    };
    let svc = Arc::new(HostService::new(Policy::default(), config).with_metrics(metrics));
    let (power_off, powered) = oneshot::channel::<()>();
    let cfg = TunnelConfig {
        endpoint: panel_addr.parse().expect("a tunnel endpoint"),
        fallbacks: Vec::new(),
        token,
        instance_id: instance.to_string(),
        tls: mtls.is_some(),
        mtls,
    };
    power(cfg, svc, power_off, powered)
}

/// A host that finds programs only under `bin_dirs`, so a test can leave one missing.
#[allow(dead_code)]
pub fn spawn_host_finding(
    panel_addr: String,
    token: String,
    instance: &str,
    config: HostConfig,
    bin_dirs: Vec<std::path::PathBuf>,
) -> oneshot::Sender<()> {
    let config = HostConfig {
        instance_id: instance.to_string(),
        ..config
    };
    let policy = Policy {
        bin_dirs,
        ..Default::default()
    };
    let svc = Arc::new(HostService::new(policy, config));
    let (power_off, powered) = oneshot::channel::<()>();
    let cfg = TunnelConfig {
        endpoint: panel_addr.parse().expect("a tunnel endpoint"),
        fallbacks: Vec::new(),
        token,
        instance_id: instance.to_string(),
        tls: false,
        mtls: None,
    };
    power(cfg, svc, power_off, powered)
}

/// A host with an explicit tunnel configuration, for fallback lists.
pub fn spawn_tunnel(cfg: TunnelConfig) -> oneshot::Sender<()> {
    let config = HostConfig {
        instance_id: cfg.instance_id.clone(),
        ..HostConfig::default()
    };
    let (power_off, powered) = oneshot::channel::<()>();
    let svc = Arc::new(HostService::new(Policy::default(), config));
    power(cfg, svc, power_off, powered)
}

fn power(
    cfg: TunnelConfig,
    svc: Arc<HostService>,
    power_off: oneshot::Sender<()>,
    powered: oneshot::Receiver<()>,
) -> oneshot::Sender<()> {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(tunnel::run(cfg, svc, async {
            let _ = powered.await;
        }));
    });
    power_off
}

pub async fn wait_until_live(server_id: u64) -> Server {
    eventually("host_runner connected", || async move {
        Server::find(server_id)
            .await
            .unwrap()
            .is_some_and(|s| grpc::is_grpc_live(&s))
    })
    .await;
    Server::query().find_or_fail(server_id).await.unwrap()
}

/// Opens a tunnel listener that demands client certificates signed by the CA, as production does.
pub async fn mtls_tunnel_listener(acceptor: agent_grpc::tls::TunnelAcceptor) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(grpc::serve_tunnels_with(listener, Some(acceptor))));
    address
}

/// Serves the whole application on a real socket, which a WebSocket upgrade needs.
pub async fn serve_panel(app: &laravel::testing::prelude::Application) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let router = app.clone().into_router();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(async move { axum::serve(listener, router).await }));
    address
}

/// A panel with the WebSocket tunnel switched on, keeping its CA out of the repository.
pub fn ws_tunnel_app() -> laravel::testing::prelude::Application {
    static CA_DIR: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| tempfile::tempdir().unwrap().keep().to_string_lossy().into_owned());
    app::testing::configure()
        .with_envs([
            ("OPENOXIDE_TUNNEL_WS", "on"),
            ("OPENOXIDE_AGENT_CA_DIR", CA_DIR.as_str()),
        ])
        .create()
}

/// What the installer puts on `server`: the panel's CA and this host's certificate.
pub fn issued_identity(server: &Server) -> TunnelMtls {
    let certs = app::services::agent::mtls::issue_agent_certs(server)
        .unwrap()
        .expect("mTLS is on");
    TunnelMtls {
        ca_pem: certs.ca_cert,
        identity: Some((certs.cert, certs.key)),
        server_name: None,
    }
}
