//! Follows `GET /containers/{id}/stats?stream=true` for every running container. Each container
//! owns one socket, one task and one slot holding its newest sample, so a slow reader costs memory
//! bounded by the number of containers and sees current values rather than a backlog.

use super::{container_info::InfoCache, docker, exec::Policy};
use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::UnixStream;
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;
use wasm_monitor::docker_stats::{Container, Details};

/// How often the container list is compared with the open sockets when Docker reports no change:
/// listing costs dockerd far more than following events.
const DISCOVER_EVERY: Duration = Duration::from_secs(10);
/// A burst of events, or a container that keeps restarting, is listed at most this often.
const LIST_GAP: Duration = Duration::from_secs(1);
/// `{"type":["container"],"event":["start","die","destroy","rename","pause","unpause","health_status"]}`
const EVENTS_PATH: &str = "/events?filters=%7B%22type%22%3A%5B%22container%22%5D%2C%22event%22%3A%5B%22start%22%2C%22die%22%2C%22destroy%22%2C%22rename%22%2C%22pause%22%2C%22unpause%22%2C%22health_status%22%5D%7D";
const LIST_TIMEOUT: Duration = Duration::from_secs(5);
/// Docker sends a sample every second; a socket this quiet is reopened.
const QUIET_LIMIT: Duration = Duration::from_secs(10);
const MAX_STREAMS: usize = 256;
const MAX_SAMPLE_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Latest {
    lines: Mutex<HashMap<String, String>>,
    /// Refreshed with every listing, and read as each sample is formatted.
    details: Mutex<HashMap<String, Details>>,
    changed: Notify,
}

/// Closes its socket when dropped.
struct Reader(JoinHandle<()>);

impl Drop for Reader {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Sends stats lines until the receiver is dropped. Containers are limited to `ids` (names or id
/// prefixes) unless it is empty. Only a failure to reach Docker at the start is returned.
pub async fn follow<T: Send + 'static>(
    policy: Arc<Policy>,
    cache: Arc<InfoCache>,
    ids: Vec<String>,
    tx: mpsc::Sender<T>,
    frame: impl Fn(String) -> T,
) -> Result<(), String> {
    let latest = Arc::new(Latest::default());
    let mut readers: HashMap<String, Reader> = HashMap::new();
    let mut listed = false;
    // Something that may have changed the list: a Docker event or an ended stream.
    let stale = Arc::new(Notify::new());
    let mut events: Option<Reader> = None;
    let mut discover = tokio::time::Instant::now();
    let mut listed_at = discover;
    // The listing in flight. It runs beside the loop, so a slow Docker never holds samples back.
    let mut listing: Option<JoinHandle<Result<Listing, String>>> = None;
    loop {
        tokio::select! {
            () = tx.closed() => return Ok(()),
            () = stale.notified() => discover = discover.min(listed_at + LIST_GAP),
            () = tokio::time::sleep_until(discover), if listing.is_none() => {
                listed_at = tokio::time::Instant::now();
                discover = listed_at + DISCOVER_EVERY;
                listing = Some(running(&policy, &cache, &ids));
            }
            result = async { listing.as_mut().expect("guarded").await }, if listing.is_some() => {
                listing = None;
                match result.map_err(|e| e.to_string()).and_then(|listed| listed) {
                    Ok((socket, containers, details)) => {
                        listed = true;
                        *latest.details.lock().unwrap_or_else(|e| e.into_inner()) = details;
                        // Without events (an older or restricted daemon) the interval still applies.
                        if events.as_ref().is_none_or(|events| events.0.is_finished()) {
                            events = Some(watch(socket.clone(), stale.clone()));
                        }
                        readers.retain(|id, reader| {
                            !reader.0.is_finished() && containers.iter().any(|c| c.id == *id)
                        });
                        latest.lines.lock().unwrap_or_else(|e| e.into_inner())
                            .retain(|id, _| readers.contains_key(id));
                        for container in containers {
                            if readers.len() < MAX_STREAMS && !readers.contains_key(&container.id) {
                                let id = container.id.clone();
                                match open(&socket, container, &latest, stale.clone()) {
                                    Ok(reader) => drop(readers.insert(id, reader)),
                                    Err(error) => tracing::warn!(%error, "could not follow container stats"),
                                }
                            }
                        }
                    }
                    Err(error) if !listed => return Err(error),
                    Err(error) => tracing::debug!(%error, "could not list containers"),
                }
            }
            () = latest.changed.notified() => {
                let lines = std::mem::take(&mut *latest.lines.lock().unwrap_or_else(|e| e.into_inner()));
                for line in lines.into_values() {
                    if tx.send(frame(line)).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
}

type Listing = (String, Vec<Container>, HashMap<String, Details>);

fn running(policy: &Arc<Policy>, cache: &Arc<InfoCache>, ids: &[String]) -> JoinHandle<Result<Listing, String>> {
    let (policy, cache, ids) = (policy.clone(), cache.clone(), ids.to_vec());
    tokio::task::spawn_blocking(move || {
        let deadline = Instant::now() + LIST_TIMEOUT;
        let (socket, mut containers) = docker::list(&policy, false, deadline, &|| false).map_err(|e| e.to_string())?;
        if !ids.is_empty() {
            containers.retain(|container| docker::selected(container, &ids));
        }
        let details = containers
            .iter()
            .map(|container| {
                let details = cache.details(&policy, &socket, container, deadline, &|| false);
                (container.id.clone(), details)
            })
            .collect();
        Ok((socket, containers, details))
    })
}

fn open(socket: &str, container: Container, latest: &Arc<Latest>, ended: Arc<Notify>) -> Result<Reader, String> {
    let path = container.stats_stream_path()?;
    let (socket, latest) = (socket.to_string(), latest.clone());
    Ok(Reader(tokio::spawn(async move {
        // Docker sends a sample every second, so silence means the socket is dead.
        let result = lines(&socket, &path, Some(QUIET_LIMIT), &mut |sample| {
            let details = latest
                .details
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&container.id)
                .cloned();
            if let Some(line) = container.stream_line(sample, &details.unwrap_or_default())? {
                latest
                    .lines
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(container.id.clone(), format!("{line}\n"));
                latest.changed.notify_one();
            }
            Ok(())
        })
        .await;
        if let Err(error) = result {
            tracing::debug!(%error, "container stats stream ended");
        }
        ended.notify_one();
    })))
}

/// Marks the listing stale whenever Docker reports a container change.
fn watch(socket: String, stale: Arc<Notify>) -> Reader {
    Reader(tokio::spawn(async move {
        let result = lines(&socket, EVENTS_PATH, None, &mut |_| {
            stale.notify_one();
            Ok(())
        })
        .await;
        if let Err(error) = result {
            tracing::debug!(%error, "Docker events stream ended");
        }
    }))
}

/// Calls `on_line` for every line of a streaming Docker endpoint until it ends, or until no line
/// arrives for `quiet_limit`. Dropping the future closes the socket.
async fn lines(
    socket: &str,
    path: &str,
    quiet_limit: Option<Duration>,
    on_line: &mut (dyn FnMut(&[u8]) -> Result<(), String> + Send),
) -> Result<(), String> {
    let failed = |error: hyper::Error| error.to_string();
    let stream = UnixStream::connect(socket)
        .await
        .map_err(|error| format!("{socket}: {error}"))?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(failed)?;
    let request = hyper::Request::get(path)
        .header(hyper::header::HOST, "localhost")
        .body(Empty::<Bytes>::new())
        .map_err(|error| error.to_string())?;
    let read = async {
        let quiet = quiet_limit.unwrap_or(Duration::from_secs(365 * 24 * 60 * 60));
        let mut silent_at = tokio::time::Instant::now() + quiet;
        let response = tokio::time::timeout_at(silent_at, sender.send_request(request))
            .await
            .map_err(|_| "timeout")?
            .map_err(failed)?;
        if !response.status().is_success() {
            return Err(format!("Docker HTTP request returned {}", response.status().as_u16()));
        }
        let mut body = response.into_body();
        let mut buffered = Vec::new();
        while let Some(frame) = tokio::time::timeout_at(silent_at, body.frame())
            .await
            .map_err(|_| "timeout")?
        {
            let Ok(data) = frame.map_err(failed)?.into_data() else {
                continue;
            };
            buffered.extend_from_slice(&data);
            while let Some(end) = buffered.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = buffered.drain(..=end).collect();
                silent_at = tokio::time::Instant::now() + quiet;
                on_line(&line)?;
            }
            if buffered.len() > MAX_SAMPLE_BYTES {
                return Err("Docker stream line is too long".to_string());
            }
        }
        Ok(())
    };
    tokio::pin!(read);
    // The connection is driven here, so one task and one drop cover the whole stream.
    tokio::select! {
        biased;
        result = &mut read => result,
        closed = connection => {
            closed.map_err(failed)?;
            read.await
        }
    }
}
