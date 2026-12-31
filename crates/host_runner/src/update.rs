//! Self-update: the new binary is staged beside the running one, verified, and swapped in by a
//! separate systemd unit that puts the old one back unless the new build reaches the panel again.

use os::OsCli;
use os::exec::{CommandExecutor, LocalExecutor};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::{Duration, Instant};

pub const SERVICE: &str = "openoxide-host";
const UPDATE_UNIT: &str = "openoxide-host-update";
/// First argument of the process that performs the swap.
pub const SWAP_COMMAND: &str = "swap-update";
/// How long the new build has to reach the panel before the old one is restored.
pub const DIAL_BACK: Duration = Duration::from_secs(60);
/// Lets the reply to `ApplyUpdate` leave before the service is restarted.
const SWAP_DELAY: Duration = Duration::from_secs(2);

type Task<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;

/// What the updater asks of the machine; faked in tests.
pub trait Supervisor: Send + Sync {
    /// Starts `program args…` outside this service's cgroup, so restarting it does not kill the swap.
    fn launch<'a>(&'a self, program: &'a Path, args: Vec<String>) -> Task<'a>;
    /// Restarts the host service.
    fn restart(&self) -> Task<'_>;
}

pub struct Systemd;

impl Supervisor for Systemd {
    fn launch<'a>(&'a self, program: &'a Path, args: Vec<String>) -> Task<'a> {
        Box::pin(async move {
            let executor = CommandExecutor::Local(LocalExecutor::new());
            OsCli::new(&executor)
                .service_api()
                .transient(UPDATE_UNIT, program.to_string_lossy().into_owned())
                .args(args)
                .collect()
                .run()
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        })
    }

    fn restart(&self) -> Task<'_> {
        Box::pin(async {
            let executor = CommandExecutor::Local(LocalExecutor::new());
            OsCli::new(&executor)
                .service(SERVICE)
                .restart()
                .run()
                .await
                .map(drop)
                .map_err(|error| error.to_string())
        })
    }
}

/// The files of one installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The binary the service runs.
    pub binary: PathBuf,
    /// Written by a host once the panel accepts its link; holds that build's sha256.
    pub marker: PathBuf,
}

impl Layout {
    /// Named after the build, so another upload cannot truncate one that is waiting to be swapped in.
    pub fn staged(&self, sha256: &str) -> PathBuf {
        let build = sha256.get(..16).unwrap_or(sha256);
        suffixed(&self.binary, &format!(".update-{build}"))
    }

    pub fn previous(&self) -> PathBuf {
        suffixed(&self.binary, ".prev")
    }

    pub fn confirm(&self, sha256: &str) {
        if let Err(error) = std::fs::write(&self.marker, sha256) {
            tracing::warn!(%error, "could not record that this build reached the panel");
        }
    }

    fn confirmed(&self, sha256: &str) -> bool {
        std::fs::read_to_string(&self.marker).is_ok_and(|found| found.trim() == sha256)
    }

    /// Keeps the running build as `.prev` and hands the staged one to a swap process. That process
    /// runs from `.prev`, the build already known to work.
    pub async fn schedule(&self, supervisor: &dyn Supervisor, sha256: &str) -> Result<(), String> {
        let previous = self.previous();
        replace(&self.binary, &previous).map_err(|e| format!("back up the running binary: {e}"))?;
        let args = vec![
            SWAP_COMMAND.to_string(),
            self.binary.to_string_lossy().into_owned(),
            self.marker.to_string_lossy().into_owned(),
            sha256.to_string(),
        ];
        supervisor.launch(&previous, args).await
    }

    /// Run by the swap process: activate the staged build, and restore `.prev` unless it confirms.
    pub async fn swap(
        &self,
        supervisor: &dyn Supervisor,
        sha256: &str,
        delay: Duration,
        dial_back: Duration,
    ) -> Result<Swap, String> {
        tokio::time::sleep(delay).await;
        let _ = std::fs::remove_file(&self.marker);
        std::fs::rename(self.staged(sha256), &self.binary).map_err(|e| format!("activate the new build: {e}"))?;
        let restarted = supervisor.restart().await;
        if restarted.is_ok() {
            let deadline = Instant::now() + dial_back;
            while Instant::now() < deadline {
                if self.confirmed(sha256) {
                    return Ok(Swap::Confirmed);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        replace(&self.previous(), &self.binary).map_err(|e| format!("restore the previous build: {e}"))?;
        supervisor.restart().await?;
        Ok(Swap::RolledBack)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Swap {
    Confirmed,
    RolledBack,
}

/// Copies `from` over `to` through a sibling, so `to` is never partial and a running binary can be
/// replaced.
fn replace(from: &Path, to: &Path) -> std::io::Result<()> {
    let sibling = suffixed(to, ".new");
    std::fs::copy(from, &sibling)?;
    std::fs::rename(&sibling, to)
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The `swap-update <binary> <marker> <sha256>` process started by [`Layout::schedule`].
pub async fn run_swap(args: &[String]) -> Result<Swap, String> {
    let [binary, marker, sha256] = args else {
        return Err("usage: swap-update <binary> <marker> <sha256>".into());
    };
    let layout = Layout {
        binary: binary.into(),
        marker: marker.into(),
    };
    layout.swap(&Systemd, sha256, SWAP_DELAY, DIAL_BACK).await
}
