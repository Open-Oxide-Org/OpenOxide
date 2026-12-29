//! Shared harness: a real in-process `openoxide-host` that dials the panel's `iroh` listener.
#![allow(dead_code)]

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use agent_proto::transport::{HostDialer, Network, PanelListener, RelayChoice};
use agent_proto::{EndpointId, SecretKey};
use app::models::Server;
use app::services::agent::{self, link};
use host_runner::capabilities::exec::Policy;
use host_runner::link::PanelLink;
use host_runner::metrics_store::MetricsStore;
use host_runner::service::{HostConfig, HostService};
use laravel::context::Context;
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

pub fn loopback() -> Network {
    Network {
        relay: RelayChoice::Disabled,
        bind: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
    }
}

/// Where a host dials the panel of this test.
#[derive(Clone, Debug)]
pub struct PanelAt {
    pub id: EndpointId,
    pub address: SocketAddr,
}

impl PanelAt {
    fn link(&self) -> PanelLink {
        PanelLink {
            id: self.id,
            addrs: vec![self.address.to_string()],
            relay: None,
        }
    }
}

/// Opens the panel's listener, as a web process does on `OPENOXIDE_IROH_BIND`.
pub async fn panel_listener() -> PanelAt {
    let listener = PanelListener::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let panel = PanelAt {
        id: listener.endpoint().id(),
        address: listener.endpoint().bound_sockets()[0],
    };
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(link::serve(listener)));
    panel
}

/// The key of the host installed on `server_id`; the same one every time it dials.
pub fn host_key(server_id: u64) -> SecretKey {
    let mut bytes = [7u8; 32];
    bytes[..8].copy_from_slice(&server_id.to_le_bytes());
    SecretKey::from_bytes(&bytes)
}

pub async fn pair(server_id: u64) -> SecretKey {
    let key = host_key(server_id);
    let mut server = Server::query().find_or_fail(server_id).await.unwrap();
    agent::pair(&mut server, &key.public().to_string()).await.unwrap();
    key
}

/// A running host. Sending on `power` — or dropping it — powers it off; `freeze` makes it go
/// silent without closing anything, as a host that lost power does.
pub struct Host {
    power: oneshot::Sender<()>,
    freeze: oneshot::Sender<()>,
}

impl Host {
    pub fn power_off(self) {
        let _ = self.power.send(());
    }

    pub fn freeze(self) -> oneshot::Sender<()> {
        let _ = self.freeze.send(());
        self.power
    }
}

/// Pairs `server_id` with a host on its own runtime (as a separate machine would) and starts it.
pub async fn spawn_host(panel: PanelAt, server_id: u64, instance: &str, config: HostConfig) -> Host {
    spawn(panel, server_id, instance, config, Policy::default(), None).await
}

/// Like [`spawn_host`], for a host that keeps its own metrics history in `metrics`.
pub async fn spawn_host_with_history(
    panel: PanelAt,
    server_id: u64,
    instance: &str,
    metrics: Arc<MetricsStore>,
) -> Host {
    let config = HostConfig::default();
    spawn(panel, server_id, instance, config, Policy::default(), Some(metrics)).await
}

/// A host whose only roots are under `root`.
pub async fn spawn_host_rooted(panel: PanelAt, server_id: u64, instance: &str, root: std::path::PathBuf) -> Host {
    let policy = Policy {
        tee_prefixes: vec![root.clone()],
        fs_roots: vec![root],
        ..Default::default()
    };
    spawn(panel, server_id, instance, HostConfig::default(), policy, None).await
}

/// A host that finds programs only under `bin_dirs`, so a test can leave one missing.
pub async fn spawn_host_finding(
    panel: PanelAt,
    server_id: u64,
    instance: &str,
    config: HostConfig,
    bin_dirs: Vec<std::path::PathBuf>,
) -> Host {
    let policy = Policy {
        bin_dirs,
        ..Default::default()
    };
    spawn(panel, server_id, instance, config, policy, None).await
}

async fn spawn(
    panel: PanelAt,
    server_id: u64,
    instance: &str,
    config: HostConfig,
    policy: Policy,
    metrics: Option<Arc<MetricsStore>>,
) -> Host {
    let config = HostConfig {
        instance_id: instance.to_string(),
        ..config
    };
    let svc = Arc::new(HostService::new(policy, config).with_metrics(metrics));
    run_host(panel, pair(server_id).await, svc)
}

/// Dials the panel with `key`, which need not be paired with anything.
pub fn run_host(panel: PanelAt, key: SecretKey, svc: Arc<HostService>) -> Host {
    let (power, powered) = oneshot::channel::<()>();
    let (freeze, frozen) = oneshot::channel::<()>();
    std::thread::spawn(move || {
        // One thread, so that blocking it silences the whole host.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dialer = HostDialer::bind(key, &loopback()).await.unwrap();
            let shutdown = async {
                tokio::pin!(powered);
                tokio::select! {
                    _ = &mut powered => {}
                    Ok(()) = frozen => {
                        std::thread::sleep(Duration::from_secs(45));
                    }
                }
            };
            host_runner::link::run(panel.link(), dialer, svc, shutdown).await;
        });
    });
    Host { power, freeze }
}

pub async fn wait_until_live(server_id: u64) -> Server {
    eventually("host_runner connected", || async move {
        Server::find(server_id)
            .await
            .unwrap()
            .is_some_and(|s| link::is_linked(&s))
    })
    .await;
    Server::query().find_or_fail(server_id).await.unwrap()
}

/// Serves the whole application on a real socket.
pub async fn serve_panel(app: &laravel::testing::prelude::Application) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let router = app.clone().into_router();
    let context = Context::current().expect("tests run inside the application");
    tokio::spawn(context.scope(async move { axum::serve(listener, router).await }));
    address
}
