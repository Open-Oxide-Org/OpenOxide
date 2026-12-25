#![allow(dead_code)]
use agent_grpc::{AgentServiceClient, AgentServiceServer};
use host_runner::capabilities::exec::Policy;
use host_runner::service::{HostConfig, HostService};
use std::path::{Path, PathBuf};
use tokio_stream::StreamExt;
use tonic::transport::Channel;

/// The default policy with `root` as its only writable root.
pub fn policy(root: &Path) -> Policy {
    Policy {
        tee_prefixes: vec![root.to_path_buf()],
        fs_roots: vec![root.to_path_buf()],
        ..Default::default()
    }
}

pub struct TestHost {
    pub dir: tempfile::TempDir,
    pub client: AgentServiceClient<Channel>,
    pub root: PathBuf,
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
    let svc = HostService::new(policy, config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(AgentServiceServer::new(svc))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener).map(|socket| {
                let socket = socket?;
                socket.set_nodelay(true)?;
                Ok::<_, std::io::Error>(socket)
            })),
    );
    let client = AgentServiceClient::connect(format!("http://{addr}")).await.unwrap();
    TestHost { dir, client, root }
}
