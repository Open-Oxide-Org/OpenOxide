#![allow(dead_code)]
use agent_proto::transport::{HostDialer, HostSession, Network, PanelListener, RelayChoice};
use agent_proto::{AgentClient, SecretKey};
use host_runner::capabilities::exec::Policy;
use host_runner::link::{self, PanelLink};
use host_runner::service::{HostConfig, HostService};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::task::JoinHandle;

/// The default policy with `root` as its only writable root.
pub fn policy(root: &Path) -> Policy {
    Policy {
        tee_prefixes: vec![root.to_path_buf()],
        fs_roots: vec![root.to_path_buf()],
        ..Default::default()
    }
}

pub fn loopback() -> Network {
    Network {
        relay: RelayChoice::Disabled,
        bind: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
    }
}

/// A panel endpoint with `svc` dialed into it over loopback, the way the daemon dials.
pub struct Linked {
    pub client: AgentClient,
    pub session: HostSession,
    pub panel: PanelListener,
    host: JoinHandle<()>,
}

impl Drop for Linked {
    fn drop(&mut self) {
        self.host.abort();
    }
}

pub async fn link(svc: Arc<HostService>) -> Linked {
    let panel = PanelListener::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let target = PanelLink {
        id: panel.endpoint().id(),
        addrs: vec![panel.endpoint().bound_sockets()[0].to_string()],
        relay: None,
    };
    let dialer = HostDialer::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let paired = dialer.id();
    let host = tokio::spawn(link::run(target, dialer, svc, std::future::pending()));
    let incoming = panel.accept().await.unwrap();
    let (session, ()) = PanelListener::handshake(incoming, async |id| (id == paired).then_some(()))
        .await
        .unwrap();
    Linked {
        client: session.client(),
        session,
        panel,
        host,
    }
}

pub struct TestHost {
    pub dir: tempfile::TempDir,
    pub client: AgentClient,
    pub root: PathBuf,
    pub linked: Linked,
}

pub async fn start_host(allow_shell: bool) -> TestHost {
    start_host_with(allow_shell, |_| {}).await
}

pub async fn start_host_with(allow_shell: bool, tweak: impl FnOnce(&mut Policy)) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    let mut policy = policy(&root);
    tweak(&mut policy);
    let config = HostConfig {
        allow_shell,
        upload_roots: vec![root.clone()],
        instance_id: "test-instance".into(),
        ..Default::default()
    };
    let linked = link(Arc::new(HostService::new(policy, config))).await;
    TestHost {
        dir,
        client: linked.client.clone(),
        root,
        linked,
    }
}
