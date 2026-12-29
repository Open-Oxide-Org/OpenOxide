//! Wakes a log stream the moment its file changes, whichever process wrote it: the server, or a
//! queue worker running beside it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::watch;

use crate::services::log_files;

/// For what changes without touching the file, such as a run expired by the scheduler.
const SAFETY: Duration = Duration::from_secs(5);
/// Where the files cannot be watched.
const UNWATCHED: Duration = Duration::from_millis(300);

type Files = Mutex<HashMap<PathBuf, watch::Sender<()>>>;

static FILES: LazyLock<Files> = LazyLock::new(Files::default);
static WATCHER: LazyLock<Mutex<Option<RecommendedWatcher>>> = LazyLock::new(|| {
    let watcher = notify::recommended_watcher(changed)
        .inspect_err(|error| tracing::warn!(%error, "log files are not watched"))
        .ok();
    Mutex::new(watcher)
});

fn changed(event: notify::Result<Event>) {
    let Ok(event) = event else { return };
    // Readers open the file too.
    if event.kind.is_access() {
        return;
    }
    let files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    for sender in event.paths.iter().filter_map(|path| files.get(path)) {
        sender.send_replace(());
    }
}

/// The changes of one log file. Subscribe before reading it, so that nothing is missed.
pub struct Changes(Option<watch::Receiver<()>>);

impl Changes {
    /// Returns on the next change, or after a while without one. Cancel safe.
    pub async fn wait(&mut self) {
        match &mut self.0 {
            Some(changed) => {
                let _ = tokio::time::timeout(SAFETY, changed.changed()).await;
            }
            None => tokio::time::sleep(UNWATCHED).await,
        }
    }
}

pub async fn changes(log_path: &str) -> Changes {
    Changes(subscribe(log_path).await)
}

async fn subscribe(log_path: &str) -> Option<watch::Receiver<()>> {
    let file = std::path::absolute(log_files::resolve(log_path)?).ok()?;
    let directory = file.parent()?;
    // The file may not exist yet, so its directory is watched.
    tokio::fs::create_dir_all(directory).await.ok()?;
    let receiver = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        files.retain(|_, sender| sender.receiver_count() > 0);
        files.entry(file.clone()).or_default().subscribe()
    };
    let mut watcher = WATCHER.lock().unwrap_or_else(PoisonError::into_inner);
    watcher
        .as_mut()?
        .watch(directory, RecursiveMode::NonRecursive)
        .inspect_err(|error| tracing::warn!(%error, "a log directory is not watched"))
        .ok()?;
    Some(receiver)
}

/// Wakes the streams of a log whose run changed status without new output, or whose output is
/// kept on a host, where there is no file here to watch.
pub async fn touch(log_path: &str) {
    let Some(file) = log_files::resolve(log_path) else {
        return;
    };
    if let Ok(key) = std::path::absolute(&file)
        && let Some(sender) = FILES.lock().unwrap_or_else(PoisonError::into_inner).get(&key)
    {
        sender.send_replace(());
    }
    if let Ok(file) = tokio::fs::OpenOptions::new().append(true).open(file).await {
        let _ = file.into_std().await.set_modified(SystemTime::now());
    }
}
