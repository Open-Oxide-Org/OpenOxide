//! `ApplyUpdate` and the swap it schedules, against a temporary installation and a fake supervisor:
//! systemd and the real binary are never touched.

mod common;

use agent_proto::Code;
use agent_proto::rpc::{CancelExecRequest, RunScriptRequest, UpdateHeader};
use common::Linked;
use host_runner::hash::sha256_hex;
use host_runner::service::{HostConfig, HostService};
use host_runner::update::{Layout, SWAP_COMMAND, Supervisor, Swap};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

async fn client(layout: &Layout, supervisor: Arc<FakeSupervisor>) -> Linked {
    let svc = HostService::new(Default::default(), HostConfig::default()).with_updater(layout.clone(), supervisor);
    common::link(Arc::new(svc)).await
}

fn header(sha256: &str, total_size: u64) -> UpdateHeader {
    UpdateHeader {
        sha256: sha256.into(),
        total_size,
    }
}

const NEW: &[u8] = b"new build";

#[tokio::test]
async fn a_checksum_mismatch_is_rejected_and_nothing_changes() {
    let host = installation();
    let supervisor = Arc::new(FakeSupervisor::default());
    let linked = client(&host.layout, supervisor.clone()).await;

    let status = linked
        .client
        .apply_update(header(&sha256_hex(b"something else"), NEW.len() as u64), NEW)
        .await
        .unwrap_err();

    assert_eq!(status.code(), Code::DataLoss);
    assert!(
        !host.layout.staged(&sha256_hex(b"something else")).exists(),
        "the staged file is removed"
    );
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
    let linked = client(&host.layout, supervisor).await;
    let sha256 = sha256_hex(NEW);

    let status = linked
        .client
        .apply_update(header(&sha256, 1000), NEW)
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::DataLoss);
    assert!(!host.layout.staged(&sha256).exists());

    let status = linked
        .client
        .apply_update(header(&sha256, NEW.len() as u64), NEW)
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::Internal);
    assert!(!host.layout.staged(&sha256).exists());
    assert_eq!(std::fs::read(&host.layout.binary).unwrap(), b"old build");
}

#[tokio::test]
async fn a_verified_upload_is_staged_and_handed_to_the_previous_build() {
    let host = installation();
    let supervisor = Arc::new(FakeSupervisor::default());
    let linked = client(&host.layout, supervisor.clone()).await;
    let sha256 = sha256_hex(NEW);

    linked
        .client
        .apply_update(header(&sha256, NEW.len() as u64), NEW)
        .await
        .unwrap();

    assert_eq!(std::fs::read(host.layout.staged(&sha256)).unwrap(), NEW);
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
    std::fs::write(host.layout.staged(&sha256_hex(NEW)), NEW).unwrap();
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

#[tokio::test]
async fn an_update_is_refused_while_a_command_runs() {
    let host = installation();
    let supervisor = Arc::new(FakeSupervisor::default());
    let config = HostConfig {
        allow_shell: true,
        ..HostConfig::default()
    };
    let svc = HostService::new(Default::default(), config).with_updater(host.layout.clone(), supervisor.clone());
    let linked = common::link(Arc::new(svc)).await;
    let script = |id: &str, script: &str| RunScriptRequest {
        script: script.into(),
        timeout_seconds: 60,
        command_id: id.into(),
        detach: true,
        stdin: Vec::new(),
    };
    let mut running = linked.client.run_script(script("long", "sleep 30")).await.unwrap();
    let sha256 = sha256_hex(NEW);

    let status = linked
        .client
        .apply_update(header(&sha256, NEW.len() as u64), NEW)
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::FailedPrecondition, "{status:?}");
    assert!(supervisor.launched.lock().unwrap().is_empty());

    linked
        .client
        .cancel_exec(CancelExecRequest {
            command_id: "long".into(),
        })
        .await
        .unwrap();
    while running.message().await.is_ok_and(|frame| frame.is_some()) {}

    linked
        .client
        .apply_update(header(&sha256, NEW.len() as u64), NEW)
        .await
        .unwrap();

    // Until the swap restarts the host, a second upload cannot touch the staged build and nothing
    // new starts.
    let status = linked
        .client
        .apply_update(header(&sha256, NEW.len() as u64), NEW)
        .await
        .unwrap_err();
    assert_eq!(status.code(), Code::Aborted, "{status:?}");
    let status = linked
        .client
        .run_script(script("late", "true"))
        .await
        .map(drop)
        .unwrap_err();
    assert_eq!(status.code(), Code::Aborted, "{status:?}");
    assert_eq!(std::fs::read(host.layout.staged(&sha256)).unwrap(), NEW);
    assert_eq!(supervisor.launched.lock().unwrap().len(), 1);
}
