use agent_grpc::AgentServiceServer;
use host_runner::capabilities::exec::Policy;
use host_runner::capabilities::toolbox::Toolbox;
use host_runner::listen::{paced, require_auth};
use host_runner::metrics_recorder;
use host_runner::metrics_store::MetricsStore;
use host_runner::service::{HostConfig, HostService, build_version};
use host_runner::tunnel::{self, PanelEndpoint, TunnelConfig};
use host_runner::update::{self, Layout, Systemd};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use tokio::signal::unix::{SignalKind, signal};
use tonic::service::Interceptor;
use tonic::service::interceptor::InterceptedService;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Status};

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = host_runner::runtime::build()?;
    let result = runtime.block_on(run());
    // Does not wait for calls stuck on Docker or a database; the tasks are still dropped, so their
    // cleanup runs.
    runtime.shutdown_background();
    result
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    let mut policy = Policy::default();
    // Extra writable/readable roots for commands, e.g. `/etc/traefik:/srv/apps`.
    for root in env("OPENOXIDE_FS_ROOTS", "").split(':').filter(|r| !r.is_empty()) {
        policy.fs_roots.push(root.into());
        policy.tee_prefixes.push(root.into());
    }
    if let Ok(sock) = std::env::var("OPENOXIDE_DOCKER_SOCKET") {
        policy.unix_sockets.insert(0, sock.into());
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == update::SWAP_COMMAND) {
        let outcome = update::run_swap(&args[1..]).await?;
        tracing::info!(?outcome, "update finished");
        return Ok(());
    }
    policy.toolbox = Toolbox::from_settings(&mut args, |key| std::env::var(key).ok())?;
    if let Some(toolbox) = &policy.toolbox {
        tracing::info!(container = %toolbox.container, image = %toolbox.image, "toolbox mode");
    }
    let config = HostConfig {
        allow_shell: env("OPENOXIDE_ALLOW_SHELL", "0") == "1",
        instance_id: std::env::var("OPENOXIDE_INSTANCE_ID").unwrap_or_else(|_| HostConfig::default().instance_id),
        ..Default::default()
    };
    let token = std::env::var("OPENOXIDE_TOKEN").ok().filter(|t| !t.is_empty());
    let instance_id = config.instance_id.clone();
    // Hashes this binary once, before any RPC needs it on the async thread.
    tokio::task::spawn_blocking(build_version).await?;
    let history = record_metrics(policy.clone());
    let toolbox = policy.toolbox.is_some();
    let mut host = HostService::new(policy, config).with_history(history);
    if let Some(layout) = updatable(toolbox) {
        host = host.with_updater(layout, Arc::new(Systemd));
    }
    let svc = Arc::new(host);
    let mut terminate = signal(SignalKind::terminate())?;
    let shutdown = async {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminate.recv() => {}
        }
        tracing::info!("shutting down");
    };

    #[cfg(feature = "tls")]
    let mtls = host_runner::tls::tunnel_mtls_from_env(|key| std::env::var(key).ok())?;
    #[cfg(not(feature = "tls"))]
    let mtls = None;

    // Dial-out mode for NAT/private VMs: the panel reaches us through the connection we open.
    let endpoint = std::env::var("OPENOXIDE_TUNNEL_URL").ok().filter(|u| !u.is_empty());
    let tunnel = match endpoint {
        Some(url) => {
            let fallbacks = env("OPENOXIDE_TUNNEL_FALLBACK_URL", "")
                .split(',')
                .filter(|url| !url.trim().is_empty())
                // A bad fallback must not take the primary link down with it.
                .filter_map(|url| {
                    url.parse::<PanelEndpoint>()
                        .inspect_err(|error| tracing::warn!(%error, "ignoring a tunnel fallback"))
                        .ok()
                })
                .collect();
            let cfg = TunnelConfig {
                endpoint: url.parse()?,
                fallbacks,
                token: token.clone().unwrap_or_default(),
                instance_id,
                tls: env("OPENOXIDE_TUNNEL_TLS", "0") == "1",
                mtls,
            };
            Some(tunnel::run(cfg, svc.clone(), std::future::pending()))
        }
        None => None,
    };

    let listen = env("OPENOXIDE_GRPC_LISTEN", "off");
    let direct = async {
        if listen == "off" {
            return std::future::pending::<Result<(), Box<dyn std::error::Error>>>().await;
        }
        let addr: SocketAddr = listen.parse()?;
        #[cfg(feature = "tls")]
        let tls_env = |key: &str| std::env::var(key).ok();
        #[cfg(feature = "tls")]
        let client_certs_required = tls_env("OPENOXIDE_TLS_CLIENT_CA").is_some_and(|ca| !ca.is_empty());
        #[cfg(not(feature = "tls"))]
        let client_certs_required = false;
        require_auth(addr, token.is_some(), client_certs_required)?;
        tracing::info!(%addr, "openoxide-host listening");
        let incoming = TcpIncoming::bind(addr)?
            .with_nodelay(Some(true))
            .with_keepalive(Some(agent_grpc::TCP_KEEPALIVE));
        let mut server = tonic::transport::Server::builder()
            .http2_keepalive_interval(Some(agent_grpc::KEEPALIVE_INTERVAL))
            .http2_keepalive_timeout(Some(agent_grpc::KEEPALIVE_TIMEOUT));
        #[cfg(feature = "tls")]
        if let Some(tls) = host_runner::tls::direct_tls_from_env(tls_env)? {
            server = server.tls_config(tls)?;
        }
        server
            .add_service(InterceptedService::new(
                AgentServiceServer::from_arc(svc.clone()),
                BearerAuth {
                    token: token.map(Into::into),
                },
            ))
            .serve_with_incoming(paced(incoming))
            .await?;
        Ok(())
    };

    tokio::select! {
        r = direct => r?,
        _ = async { match tunnel { Some(t) => t.await, None => std::future::pending().await } } => {}
        _ = shutdown => {}
    }
    Ok(())
}

/// Self-update needs the systemd install this binary is run from: a container or a build run by
/// hand has nothing to restart it.
fn updatable(toolbox: bool) -> Option<Layout> {
    let installed = Path::new("/usr/local/bin/openoxide-host");
    let running = std::env::current_exe().ok()?;
    // Only a tunnel dialed by the new build confirms it, so a host without one would always roll back.
    let dials = !env("OPENOXIDE_TUNNEL_URL", "").is_empty();
    (dials && !toolbox && running == installed && Path::new("/run/systemd/system").is_dir()).then(|| Layout {
        binary: installed.into(),
        marker: Path::new(&env("OPENOXIDE_DATA_DIR", "/var/lib/openoxide")).join("update.confirmed"),
    })
}

/// Starts the usage history. A host that cannot keep one yet still runs, and the panel stores its
/// samples until it can.
fn record_metrics(policy: Policy) -> Arc<OnceLock<Arc<MetricsStore>>> {
    let path = Path::new(&env("OPENOXIDE_DATA_DIR", "/var/lib/openoxide")).join("metrics.sqlite");
    let history = Arc::new(OnceLock::new());
    let kept = metrics_recorder::keep(
        path,
        policy,
        "/".into(),
        history.clone(),
        metrics_recorder::REOPEN_EVERY,
    );
    if let Err(error) = kept {
        tracing::warn!(%error, "metrics history is off");
    }
    history
}

/// Static bearer check for the direct listener (the tunnel authenticates in its hello line).
#[derive(Clone)]
struct BearerAuth {
    token: Option<Arc<str>>,
}

impl Interceptor for BearerAuth {
    fn call(&mut self, req: Request<()>) -> Result<Request<()>, Status> {
        let Some(token) = &self.token else { return Ok(req) };
        let presented = req
            .metadata()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "));
        if presented.is_some_and(|p| constant_time_eq(p.as_bytes(), token.as_bytes())) {
            Ok(req)
        } else {
            Err(Status::unauthenticated("bad token"))
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
