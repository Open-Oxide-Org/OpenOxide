//! Commands that outlive the stream that started them. Each keeps a bounded tail of its output, so
//! a panel that lost the link can rejoin by command id and collect what it missed.

use agent_grpc::Status;
use agent_grpc::v1::{ExecTaskOutput, ExecTaskOutputKind};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio_stream::wrappers::ReceiverStream;

/// Output kept per command; the panel stores no more than this either.
pub const OUTPUT_BYTES: usize = 256 * 1024;
/// Commands remembered at once, running or finished.
const MAX_JOBS: usize = 64;
/// How long a finished command stays attachable.
const KEEP_FINISHED: Duration = Duration::from_secs(15 * 60);

type Digest = [u8; 32];

fn digest(id: &str) -> Digest {
    <sha2::Sha256 as sha2::Digest>::digest(id.as_bytes()).into()
}

#[derive(Default)]
struct State {
    frames: VecDeque<ExecTaskOutput>,
    bytes: usize,
    last_seq: u64,
    /// Highest sequence handed to the current reader.
    sent: u64,
    /// Which reader is current; a newer attach supersedes an older one.
    generation: u64,
    attached: bool,
    finished: Option<Instant>,
}

pub struct Job {
    state: Mutex<State>,
    changed: watch::Sender<()>,
    cancelled: AtomicBool,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changed: watch::Sender::new(()),
            cancelled: AtomicBool::new(false),
        }
    }
}

impl Job {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Stores one output frame from the command's thread. With nobody attached the oldest output is
    /// dropped to make room; an attached reader that is behind holds the command back instead.
    /// `false` once the command is cancelled or past `deadline`.
    pub fn push(&self, mut frame: ExecTaskOutput, deadline: Option<Instant>) -> bool {
        loop {
            {
                let mut state = self.state();
                while state.bytes + frame.data.len() > OUTPUT_BYTES
                    && state
                        .frames
                        .front()
                        .is_some_and(|oldest| !state.attached || oldest.seq <= state.sent)
                {
                    let oldest = state.frames.pop_front().expect("checked above");
                    state.bytes -= oldest.data.len();
                }
                if state.bytes + frame.data.len() <= OUTPUT_BYTES || state.frames.is_empty() {
                    state.last_seq += 1;
                    frame.seq = state.last_seq;
                    state.bytes += frame.data.len();
                    state.frames.push_back(frame);
                    drop(state);
                    self.changed.send_replace(());
                    return true;
                }
            }
            if self.is_cancelled() || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Records the closing frame.
    pub fn finish(&self, mut frame: ExecTaskOutput) {
        {
            let mut state = self.state();
            state.last_seq += 1;
            frame.seq = state.last_seq;
            state.frames.push_back(frame);
            state.finished = Some(Instant::now());
        }
        self.changed.send_replace(());
    }

    /// Replays the output after `after_seq`, then follows the command to its closing frame.
    pub fn attach(self: Arc<Self>, after_seq: u64) -> ReceiverStream<Result<ExecTaskOutput, Status>> {
        let (tx, rx) = mpsc::channel(8);
        let generation = {
            let mut state = self.state();
            state.generation += 1;
            state.attached = true;
            state.sent = after_seq;
            state.generation
        };
        let mut changed = self.changed.subscribe();
        self.changed.send_replace(());
        tokio::spawn(async move {
            let mut cursor = after_seq;
            loop {
                changed.borrow_and_update();
                let next = {
                    let state = self.state();
                    if state.generation != generation {
                        return;
                    }
                    state.frames.iter().find(|frame| frame.seq > cursor).cloned()
                };
                let Some(frame) = next else {
                    tokio::select! {
                        _ = changed.changed() => continue,
                        () = tx.closed() => break,
                    }
                };
                cursor = frame.seq;
                let last = is_closing(&frame);
                if tx.send(Ok(frame)).await.is_err() {
                    break;
                }
                let mut state = self.state();
                if state.generation == generation {
                    state.sent = cursor;
                }
                if last {
                    break;
                }
            }
            let mut state = self.state();
            if state.generation == generation {
                state.attached = false;
            }
        });
        ReceiverStream::new(rx)
    }
}

fn is_closing(frame: &ExecTaskOutput) -> bool {
    matches!(
        ExecTaskOutputKind::try_from(frame.kind),
        Ok(ExecTaskOutputKind::ExecTaskOutputExit | ExecTaskOutputKind::ExecTaskOutputError)
    )
}

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<Digest, Arc<Job>>>);

impl Jobs {
    fn jobs(&self) -> MutexGuard<'_, HashMap<Digest, Arc<Job>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a command, forgetting the longest-finished one when full.
    pub fn start(&self, command_id: &str) -> Result<Arc<Job>, Status> {
        let mut jobs = self.jobs();
        jobs.retain(|_, job| job.state().finished.is_none_or(|at| at.elapsed() < KEEP_FINISHED));
        if jobs.len() >= MAX_JOBS {
            let oldest = jobs
                .iter()
                .filter_map(|(id, job)| Some((job.state().finished?, *id)))
                .min();
            let Some((_, oldest)) = oldest else {
                return Err(Status::resource_exhausted("too many commands are running"));
            };
            jobs.remove(&oldest);
        }
        let job = Arc::<Job>::default();
        jobs.insert(digest(command_id), job.clone());
        Ok(job)
    }

    pub fn get(&self, command_id: &str) -> Option<Arc<Job>> {
        self.jobs().get(&digest(command_id)).cloned()
    }

    pub fn forget(&self, command_id: &str) {
        self.jobs().remove(&digest(command_id));
    }
}
