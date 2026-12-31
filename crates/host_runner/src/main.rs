use agent_proto::transport::{HostDialer, Network, RelayChoice};
use host_runner::capabilities::exec::{Policy, protected_files};
use host_runner::link::{self, PanelLink};
use host_runner::metrics_recorder;
use host_runner::metrics_store::MetricsStore;
use host_runner::service::{HostConfig, HostService, build_version};
use host_runner::update::{self, Layout, Systemd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tokio::signal::unix::{SignalKind, signal};
use tracing::level_filters::LevelFilter;

/// Prints this host's `EndpointId`, creating its key on first use.
const IDENTITY_COMMAND: &str = "identity";

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn data_dir() -> PathBuf {
    env("OPENOXIDE_DATA_DIR", "/var/lib/openoxide").into()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some(IDENTITY_COMMAND) {
        println!("{}", host_runner::identity::load(&data_dir())?.public());
        return Ok(());
    }
    let runtime = host_runner::runtime::build()?;
    let result = runtime.block_on(run());
    // Does not wait for calls stuck on Docker or a database; the tasks are still dropped, so their
    // cleanup runs.
    runtime.shutdown_background();
    result
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    // One level for everything, so that no filter syntax has to be linked in.
    let level = env("OPENOXIDE_LOG", "info").parse().unwrap_or(LevelFilter::INFO);
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(level)
        .init();
    let mut policy = Policy::default();
    policy.protected.extend(protected_files(&data_dir()));
    // Extra writable/readable roots for commands, e.g. `/etc/traefik:/srv/apps`.
    for root in env("OPENOXIDE_FS_ROOTS", "").split(':').filter(|r| !r.is_empty()) {
        policy.fs_roots.push(root.into());
        policy.tee_prefixes.push(root.into());
    }
    if let Ok(sock) = std::env::var("OPENOXIDE_DOCKER_SOCKET") {
        policy.unix_sockets.insert(0, sock.into());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == update::SWAP_COMMAND) {
        let outcome = update::run_swap(&args[1..]).await?;
        tracing::info!(?outcome, "update finished");
        return Ok(());
    }
    let config = HostConfig {
        allow_shell: env("OPENOXIDE_ALLOW_SHELL", "0") == "1",
        instance_id: std::env::var("OPENOXIDE_INSTANCE_ID").unwrap_or_else(|_| HostConfig::default().instance_id),
        ..Default::default()
    };
    let panel = PanelLink::from_env(|key| std::env::var(key).ok())?;
    // Hashes this binary once, before any call needs it on the async thread.
    tokio::task::spawn_blocking(build_version).await?;
    let history = record_metrics(policy.clone());
    let mut host = HostService::new(policy, config).with_history(history);
    if let Some(layout) = updatable(panel.is_some()) {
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

    let Some(panel) = panel else {
        tracing::warn!("no panel is configured ({} is empty)", link::PANEL_ID_ENV);
        shutdown.await;
        return Ok(());
    };
    let network = Network {
        relay: RelayChoice::from_env()?,
        bind: None,
    };
    let dialer = HostDialer::bind(host_runner::identity::load(&data_dir())?, &network).await?;
    link::run(panel, dialer, svc, shutdown).await;
    Ok(())
}

/// Self-update needs the systemd install this binary is run from: a container or a build run by
/// hand has nothing to restart it. Only a link dialed by the new build confirms it, so a host
/// without a panel would always roll back.
fn updatable(dials: bool) -> Option<Layout> {
    let installed = Path::new("/usr/local/bin/openoxide-host");
    let running = std::env::current_exe().ok()?;
    (dials && running == installed && Path::new("/run/systemd/system").is_dir()).then(|| Layout {
        binary: installed.into(),
        marker: data_dir().join("update.confirmed"),
    })
}

/// Starts the usage history. A host that cannot keep one yet still runs, and the panel stores its
/// samples until it can.
fn record_metrics(policy: Policy) -> Arc<OnceLock<Arc<MetricsStore>>> {
    let path = data_dir().join("metrics.sqlite");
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
