//! An Engine API on a Unix socket whose routes can be broken while it serves.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

use crate::harness::SOCKET;

pub const SAMPLE: &str = r#"{"cpu_stats":{"cpu_usage":{"total_usage":120},"online_cpus":2,"system_cpu_usage":2000},"precpu_stats":{"cpu_usage":{"total_usage":100},"system_cpu_usage":1000},"memory_stats":{"usage":1000,"limit":2000}}"#;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Route {
    List,
    Inspect,
    OneShot,
    Stats,
    Events,
    Network,
    ExecCreate,
    ExecStart,
    ExecInspect,
    Pull,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    /// Accept, read the request, never answer.
    Hang,
    /// One byte of the reply every so often, never a newline.
    Drip(Duration),
    /// This many bytes of body without end of line or end of head.
    Bomb(usize),
    /// Send only this many bytes of the normal reply, then close.
    Cut(usize),
}

#[derive(Default)]
pub struct State {
    pub containers: Mutex<Vec<(String, String)>>,
    pub faults: Mutex<HashMap<Route, Fault>>,
    /// Containers whose inspect and stats are never answered.
    pub hung: Mutex<Vec<String>>,
    pub label_bytes: AtomicUsize,
    pub open: AtomicUsize,
}

pub struct FakeDocker {
    pub state: Arc<State>,
    accept: Option<tokio::task::JoinHandle<()>>,
    connections: Arc<Mutex<Vec<tokio::task::AbortHandle>>>,
}

impl FakeDocker {
    pub fn start(count: usize) -> FakeDocker {
        let state = Arc::new(State::default());
        *state.containers.lock().unwrap() = (0..count).map(|i| (format!("c{i:05}"), format!("app-{i}"))).collect();
        let mut fake = FakeDocker {
            state,
            accept: None,
            connections: Arc::default(),
        };
        fake.listen();
        fake
    }

    pub fn listen(&mut self) {
        let _ = std::fs::create_dir_all("/tmp/sock");
        let _ = std::fs::remove_file(SOCKET);
        let listener = UnixListener::bind(SOCKET).unwrap();
        let (state, connections) = (self.state.clone(), self.connections.clone());
        self.accept = Some(tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = state.clone();
                let task = tokio::spawn(async move {
                    state.open.fetch_add(1, Ordering::SeqCst);
                    let _open = Open(state.clone());
                    serve(state, stream).await;
                });
                connections.lock().unwrap().push(task.abort_handle());
            }
        }));
    }

    /// dockerd going away: the socket disappears and every connection drops.
    pub fn stop(&mut self) {
        if let Some(accept) = self.accept.take() {
            accept.abort();
        }
        for connection in self.connections.lock().unwrap().drain(..) {
            connection.abort();
        }
        let _ = std::fs::remove_file(SOCKET);
    }

    pub fn fault(&self, route: Route, fault: Fault) {
        self.state.faults.lock().unwrap().insert(route, fault);
    }

    pub fn clear(&self) {
        self.state.faults.lock().unwrap().clear();
        self.state.hung.lock().unwrap().clear();
    }

    pub fn open(&self) -> usize {
        self.state.open.load(Ordering::SeqCst)
    }
}

impl Drop for FakeDocker {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Open(Arc<State>);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::SeqCst);
    }
}

fn route(path: &str) -> Route {
    if path.starts_with("/containers/json") {
        Route::List
    } else if path.starts_with("/events") {
        Route::Events
    } else if path.starts_with("/networks") {
        Route::Network
    } else if path.starts_with("/images/create") {
        Route::Pull
    } else if path.ends_with("/exec") {
        Route::ExecCreate
    } else if path.starts_with("/exec/") && path.ends_with("/start") {
        Route::ExecStart
    } else if path.starts_with("/exec/") {
        Route::ExecInspect
    } else if path.contains("/stats?stream=true") {
        Route::Stats
    } else if path.contains("/stats?") {
        Route::OneShot
    } else {
        Route::Inspect
    }
}

fn ok(body: &str) -> Vec<u8> {
    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

fn chunk(data: &str) -> String {
    format!("{:x}\r\n{data}\r\n", data.len())
}

const CHUNKED: &str = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";

async fn serve(state: Arc<State>, mut stream: UnixStream) {
    let mut raw = Vec::new();
    let mut byte = [0u8; 1024];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut byte).await {
            Ok(0) | Err(_) => return,
            Ok(n) => raw.extend_from_slice(&byte[..n]),
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
    let route = route(&path);

    let hung = matches!(route, Route::Inspect | Route::OneShot | Route::Stats)
        && state.hung.lock().unwrap().iter().any(|id| path.contains(id.as_str()));
    let fault = if hung {
        Some(Fault::Hang)
    } else {
        state.faults.lock().unwrap().get(&route).copied()
    };

    let reply: Vec<u8> = match route {
        Route::List => {
            let labels = "l".repeat(state.label_bytes.load(Ordering::SeqCst));
            let list: Vec<String> = state
                .containers
                .lock()
                .unwrap()
                .iter()
                .map(|(id, name)| format!(r#"{{"Id":"{id}","Names":["/{name}"],"Labels":{{"a":"{labels}"}}}}"#))
                .collect();
            ok(&format!("[{}]", list.join(",")))
        }
        Route::OneShot => ok(SAMPLE),
        Route::Stats => format!("{CHUNKED}{}", chunk(&format!("{SAMPLE}\n"))).into_bytes(),
        Route::Events => CHUNKED.into(),
        Route::ExecCreate => {
            let body = r#"{"Id":"e1"}"#;
            format!("HTTP/1.1 201 Created\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
        }
        Route::ExecStart => {
            b"HTTP/1.1 101 UPGRADED\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n\x01\0\0\0\0\0\0\x03ok\n".to_vec()
        }
        Route::ExecInspect => ok(r#"{"Running":false,"ExitCode":0,"Pid":0}"#),
        Route::Inspect => ok(
            r#"{"Id":"x","State":{"Running":true},"Config":{"Image":"redis:8","Env":[],"Labels":{}},"Args":[],"HostConfig":{},"NetworkSettings":{"Networks":{"openoxide":{"IPAddress":"127.0.0.1"}}}}"#,
        ),
        Route::Network => ok("{}"),
        Route::Pull => ok("{\"status\":\"done\"}\n"),
    };

    match fault {
        Some(Fault::Hang) => {
            let _ = stream.read(&mut byte).await;
        }
        Some(Fault::Drip(every)) => {
            // A valid head, then a body that only ever trickles.
            if stream.write_all(CHUNKED.as_bytes()).await.is_err() || stream.write_all(b"7fffffff\r\n").await.is_err() {
                return;
            }
            while stream.write_all(b"a").await.is_ok() {
                tokio::time::sleep(every).await;
            }
        }
        Some(Fault::Bomb(bytes)) => {
            let head: &str = match route {
                Route::ExecStart => "HTTP/1.1 101 UPGRADED\r\nX-Bomb: ",
                _ => "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            };
            if stream.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let block = vec![b'a'; 64 * 1024];
            let mut sent = 0;
            while sent < bytes && stream.write_all(&block).await.is_ok() {
                sent += block.len();
            }
        }
        Some(Fault::Cut(bytes)) => {
            let _ = stream.write_all(&reply[..bytes.min(reply.len())]).await;
        }
        None => match route {
            Route::Stats => {
                if stream.write_all(&reply).await.is_err() {
                    return;
                }
                let line = chunk(&format!("{SAMPLE}\n"));
                loop {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if stream.write_all(line.as_bytes()).await.is_err() {
                        return;
                    }
                }
            }
            Route::Events => {
                let _ = stream.write_all(&reply).await;
                let _ = stream.read(&mut byte).await;
            }
            _ => {
                let _ = stream.write_all(&reply).await;
                let _ = stream.shutdown().await;
            }
        },
    }
}

/// A dockerd that has stopped accepting: a full backlog makes `connect` itself block.
pub struct NeverAccept {
    _listener: std::os::unix::net::UnixListener,
    _queued: Vec<std::os::fd::OwnedFd>,
}

pub fn never_accept() -> NeverAccept {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let _ = std::fs::remove_file(SOCKET);
    let listener = std::os::unix::net::UnixListener::bind(SOCKET).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let mut queued = Vec::new();
    for _ in 0..16 {
        unsafe {
            let fd = libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            );
            let fd = OwnedFd::from_raw_fd(fd);
            let mut address: libc::sockaddr_un = std::mem::zeroed();
            address.sun_family = libc::AF_UNIX as _;
            for (slot, byte) in address.sun_path.iter_mut().zip(SOCKET.bytes()) {
                *slot = byte as _;
            }
            let length = std::mem::size_of::<libc::sockaddr_un>() as u32;
            if libc::connect(fd.as_raw_fd(), (&raw const address).cast(), length) != 0 {
                break;
            }
            queued.push(fd);
        }
    }
    NeverAccept {
        _listener: listener,
        _queued: queued,
    }
}
