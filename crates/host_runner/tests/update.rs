//! `ApplyUpdate` and the swap it schedules, against a temporary installation and a fake supervisor:
//! systemd and the real binary are never touched.

mod common;

use agent_grpc::Code;
use agent_grpc::v1::{UpdateHeader, UpdateMessage, update_message};
use agent_grpc::{AgentServiceClient, AgentServiceServer};
use host_runner::hash::sha256_hex;
use host_runner::service::{HostConfig, HostService};
use host_runner::update::{Layout, SWAP_COMMAND, Supervisor, Swap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tonic::transport::Channel;

#[derive(Default)]
struct FakeSupervisor {
    launched: Mutex<Vec<(PathBuf, Vec<String>)>>,
    restarted: Mutex<Vec<Vec<u8>>>,
    /// The binary each restart found, recorded from here.
    binary: PathBuf,
    /// Plays the new build: confirms the link on the first restart.
    confirms: Option<(PathBuf, String)>,
    refuse_launch: bool,
    fail_first_restart: bool,
}

type Task<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

impl Supervisor for FakeSupervisor {
    fn launch<'a>(&'a self, program: &'a Path, args: Vec<String>) -> Task<'a> {
        Box::pin(async move {
            if self.refuse_launch {
                return Err("systemd said no".into());
            }
            self.launched.lock().unwrap().push((program.to_path_buf(), args));
            Ok(())
        })
    }

    fn restart(&self) -> Task<'_> {
        Box::pin(async {
            let first = {
                let mut restarted = self.restarted.lock().unwrap();
                restarted.push(std::fs::read(&self.binary).unwrap_or_default());
                restarted.len() == 1
            };
            if first && self.fail_first_restart {
                return Err("restart failed".into());
            }
            if let Some((marker, sha256)) = self.confirms.as_ref().filter(|_| first) {
                std::fs::write(marker, sha256).unwrap();
            }
            Ok(())
        })
    }
}

struct Installation {
    _dir: tempfile::TempDir,
    layout: Layout,
}

fn installation() -> Installation {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout {
        binary: dir.path().join("openoxide-host"),
        marker: dir.path().join("update.confirmed"),
    };
    std::fs::write(&layout.binary, b"old build").unwrap();
    Installation { _dir: dir, layout }
}

async fn client(layout: &Layout, supervisor: Arc<FakeSupervisor>) -> AgentServiceClient<Channel> {
    let svc = HostService::new(Default::default(), HostConfig::default()).with_updater(layout.clone(), supervisor);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(
        tonic::transport::Server::builder()
            .add_service(AgentServiceServer::new(svc))
            .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener)),
    );
    AgentServiceClient::connect(format!("http://{address}")).await.unwrap()
}

fn upload(sha256: &str, declared: u64, data: &[u8]) -> impl tokio_stream::Stream<Item = UpdateMessage> + use<> {
    tokio_stream::iter(vec![
        UpdateMessage {
            message: Some(update_message::Message::Header(UpdateHeader {
                sha256: sha256.into(),
                total_size: declared,
            })),
        },
        UpdateMessage {
            message: Some(update_message::Message::Data(data.to_vec())),
        },
    ])
}

const NEW: &[u8] = b"new build";

#[tokio::test]
async fn a_checksum_mismatch_is_rejected_and_nothing_changes() {
    let host = installation();
    let supervisor = Arc::new(FakeSupervisor::default());
    let mut client = client(&host.layout, supervisor.clone()).await;

    let status = client
        .apply_update(upload(&sha256_hex(b"something else"), NEW.len() as u64, NEW))
        .await
        .unwrap_err();

    assert_eq!(status.code(), Code::DataLoss);
    assert!(!host.layout.staged().exists(), "the staged file is removed");
    assert!(!host.layout.previous().exists());
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), b"old build");
    assert!(supervisor.launched.lock().unwrap().is_empty());
}

#[tokio::test]
async fn short_uploads_and_failed_launches_leave_no_staging_behind() {
    let host = installation();
    let supervisor = Arc::new(FakeSupervisor {
        refuse_launch: true,
        ..Default::default()
    });
    let mut client = client(&host.layout, supervisor).await;
    let sha256 = sha256_hex(NEW);

    let status = client.apply_update(upload(&sha256, 1000, NEW)).await.unwrap_err();
    assert_eq!(status.code(), Code::DataLoss);
    assert!(!host.layout.staged().exists());

    let status = client
        .apply_update(upload(&sha256, NEW.len() as u64, NEW))
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::Internal);
    assert!(!host.layout.staged().exists());
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), b"old build");
}

#[tokio::test]
async fn a_verified_upload_is_staged_and_handed_to_the_previous_build() {
    let host = installation();
    let supervisor = Arc::new(FakeSupervisor::default());
    let mut client = client(&host.layout, supervisor.clone()).await;
    let sha256 = sha256_hex(NEW);

    client
        .apply_update(upload(&sha256, NEW.len() as u64, NEW))
        .await
        .unwrap();

    assert_eq!(std::fs::read(host.layout.staged()).unwrap(), NEW);
    assert_eq!(std::fs::read(host.layout.previous()).unwrap(), b"old build");
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), b"old build");
    let launched = supervisor.launched.lock().unwrap();
    let (program, args) = &launched[0];
    assert_eq!(program, &host.layout.previous());
    assert_eq!(args[0], SWAP_COMMAND);
    assert_eq!(args[3], sha256);
}

async fn swap_with(tweak: impl FnOnce(&mut FakeSupervisor, &Layout)) -> (Installation, Arc<FakeSupervisor>, Swap) {
    let host = installation();
    std::fs::write(host.layout.staged(), NEW).unwrap();
    std::fs::copy(&host.layout.binary, host.layout.previous()).unwrap();
    let mut supervisor = FakeSupervisor {
        binary: host.layout.binary.clone(),
        ..Default::default()
    };
    tweak(&mut supervisor, &host.layout);
    let supervisor = Arc::new(supervisor);
    let outcome = host
        .layout
        .swap(
            supervisor.as_ref(),
            &sha256_hex(NEW),
            Duration::ZERO,
            Duration::from_millis(300),
        )
        .await
        .unwrap();
    (host, supervisor, outcome)
}

#[tokio::test]
async fn a_build_that_reaches_the_panel_is_kept() {
    let (host, supervisor, outcome) = swap_with(|fake, layout| {
        fake.confirms = Some((layout.marker.clone(), sha256_hex(NEW)));
    })
    .await;

    assert_eq!(outcome, Swap::Confirmed);
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), NEW);
    assert_eq!(supervisor.restarted.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_build_that_never_reaches_the_panel_is_rolled_back() {
    // A marker left by the old build, and one for another digest, confirm nothing.
    let (host, supervisor, outcome) = swap_with(|fake, layout| {
        std::fs::write(&layout.marker, sha256_hex(NEW)).unwrap();
        fake.confirms = Some((layout.marker.clone(), sha256_hex(b"other")));
    })
    .await;

    assert_eq!(outcome, Swap::RolledBack);
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), b"old build");
    assert_eq!(
        *supervisor.restarted.lock().unwrap(),
        [NEW.to_vec(), b"old build".to_vec()]
    );
    assert!(host.layout.previous().exists());
}

#[tokio::test]
async fn a_failed_restart_is_rolled_back() {
    let (host, _, outcome) = swap_with(|fake, _| fake.fail_first_restart = true).await;

    assert_eq!(outcome, Swap::RolledBack);
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), b"old build");
}
