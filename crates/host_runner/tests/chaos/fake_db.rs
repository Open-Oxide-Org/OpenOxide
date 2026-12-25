//! Listeners that speak just enough of each database protocol to fail in chosen ways.

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Ok,
    /// Accept and say nothing.
    Hang,
    AuthRefused,
    /// A bulk string (Redis) or row (Postgres) of this many bytes.
    Bomb(usize),
    Garbage,
}

pub struct FakeDb {
    pub port: u16,
    pub mode: Arc<Mutex<Mode>>,
    pub logins: Arc<AtomicUsize>,
    pub connections: Arc<AtomicUsize>,
    pub open: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeDb {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone, Copy)]
pub enum Engine {
    Redis,
    /// Completes the login, then never answers a query unless `Mode::Ok`/`Bomb`.
    Postgres,
}

pub async fn redis(mode: Mode) -> FakeDb {
    start(Engine::Redis, mode).await
}

pub async fn postgres(mode: Mode) -> FakeDb {
    start(Engine::Postgres, mode).await
}

async fn start(engine: Engine, mode: Mode) -> FakeDb {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mode = Arc::new(Mutex::new(mode));
    let (logins, connections, open) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let shared = (mode.clone(), logins.clone(), connections.clone(), open.clone());
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (mode, logins, connections, open) = shared.clone();
            connections.fetch_add(1, Ordering::SeqCst);
            open.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mode = *mode.lock().unwrap();
                match engine {
                    Engine::Redis => serve_redis(stream, mode, &logins).await,
                    Engine::Postgres => serve_postgres(stream, mode, &logins).await,
                };
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    FakeDb {
        port,
        mode,
        logins,
        connections,
        open,
        task,
    }
}

/// Waits for the client to go away.
async fn drain(stream: &mut TcpStream) {
    let mut buf = [0u8; 4096];
    while matches!(stream.read(&mut buf).await, Ok(n) if n > 0) {}
}

async fn serve_redis(mut stream: TcpStream, mode: Mode, logins: &AtomicUsize) -> Option<()> {
    if mode == Mode::Hang {
        drain(&mut stream).await;
        return None;
    }
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = stream.read(&mut buf).await.ok().filter(|n| *n > 0)?;
        let text = String::from_utf8_lossy(&buf[..n]).to_ascii_uppercase();
        // One reply per command array in the packet.
        for command in text.split('*').filter(|c| !c.is_empty()) {
            let word = command.split("\r\n").nth(2).unwrap_or("");
            match word {
                "AUTH" | "HELLO" => {
                    logins.fetch_add(1, Ordering::SeqCst);
                    if mode == Mode::AuthRefused {
                        stream
                            .write_all(b"-WRONGPASS invalid username-password pair\r\n")
                            .await
                            .ok()?;
                    } else {
                        stream.write_all(b"+OK\r\n").await.ok()?;
                    }
                }
                "CLIENT" | "SELECT" => stream.write_all(b"+OK\r\n").await.ok()?,
                _ => match mode {
                    Mode::Bomb(size) => {
                        stream.write_all(format!("${size}\r\n").as_bytes()).await.ok()?;
                        let block = vec![b'a'; 64 * 1024];
                        let mut left = size;
                        while left > 0 {
                            let take = left.min(block.len());
                            stream.write_all(&block[..take]).await.ok()?;
                            left -= take;
                        }
                        stream.write_all(b"\r\n").await.ok()?;
                    }
                    Mode::Garbage => stream.write_all(b"\xff\xfe nonsense\r\n").await.ok()?,
                    _ => {
                        let info =
                            "connected_clients:3\r\nmaxclients:100\r\nused_memory:5\r\ntotal_commands_processed:9\r\n";
                        stream
                            .write_all(format!("${}\r\n{info}\r\n", info.len()).as_bytes())
                            .await
                            .ok()?;
                    }
                },
            }
        }
    }
}

fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend(((body.len() + 4) as u32).to_be_bytes());
    out.extend(body);
    out
}

async fn serve_postgres(mut stream: TcpStream, mode: Mode, logins: &AtomicUsize) -> Option<()> {
    if mode == Mode::Hang {
        drain(&mut stream).await;
        return None;
    }
    let mut buf = vec![0u8; 16 * 1024];
    stream.read(&mut buf).await.ok().filter(|n| *n > 0)?;
    logins.fetch_add(1, Ordering::SeqCst);
    if mode == Mode::AuthRefused {
        let error = b"SFATAL\0C28P01\0Mpassword authentication failed\0\0";
        stream.write_all(&message(b'E', error)).await.ok()?;
        return None;
    }
    let mut ready = message(b'R', &0u32.to_be_bytes());
    ready.extend(message(b'Z', b"I"));
    stream.write_all(&ready).await.ok()?;
    // Logged in and silent from here on.
    drain(&mut stream).await;
    Some(())
}
