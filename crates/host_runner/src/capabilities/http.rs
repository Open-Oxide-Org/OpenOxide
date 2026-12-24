//! Minimal HTTP/1.1 client for the Docker Engine socket and loopback services (Traefik API,
//! app health checks). One request per connection, hard time and size limits, body can be
//! streamed so `docker logs -f` style endpoints work under the invocation deadline.

use super::exec::Policy;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

pub const MAX_BODY_BYTES: usize = 1 << 20;
const MAX_HEAD_BYTES: usize = 32 * 1024;
/// Cancellation is checked between reads. A quiet connection is woken less and less often, up to
/// `IDLE_SLICE`, which bounds how late a cancellation is noticed.
const FIRST_SLICE: Duration = Duration::from_millis(100);
const IDLE_SLICE: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("timeout")]
    Timeout,
    #[error("cancelled")]
    Cancelled,
    /// The request is not one the policy lets out.
    #[error("{0}")]
    Refused(String),
    #[error("{context}: {source}")]
    Io { context: String, source: std::io::Error },
    /// The peer hung up before the reply was complete.
    #[error("connection closed {0}")]
    Truncated(&'static str),
    #[error("{0}")]
    Malformed(&'static str),
}

fn io_error(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> HttpError {
    let context = context.into();
    move |source| HttpError::Io { context, source }
}

#[derive(Debug, Deserialize)]
pub struct HttpRequest {
    /// Unix socket path (must be listed in `Policy::unix_sockets`) ...
    #[serde(default)]
    pub socket: Option<String>,
    /// ... or a loopback `host:port`.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default = "get")]
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

fn get() -> String {
    "GET".into()
}

#[derive(Debug)]
pub struct Head {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
}

enum Conn {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Conn {
    fn set_read_timeout(&self, d: Duration) {
        let d = Some(d.max(Duration::from_millis(1)));
        let _ = match self {
            Conn::Unix(s) => s.set_read_timeout(d),
            Conn::Tcp(s) => s.set_read_timeout(d),
        };
    }

    fn set_write_timeout(&self, d: Duration) {
        let d = Some(d.max(Duration::from_millis(1)));
        let _ = match self {
            Conn::Unix(s) => s.set_write_timeout(d),
            Conn::Tcp(s) => s.set_write_timeout(d),
        };
    }
}
impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Conn::Unix(s) => s.read(buf),
            Conn::Tcp(s) => s.read(buf),
        }
    }
}
impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Conn::Unix(s) => s.write(buf),
            Conn::Tcp(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `UnixStream::connect` waits forever once a server that stopped accepting has a full backlog, so
/// the socket connects without blocking and asks again until the deadline.
pub(super) fn connect_unix(
    path: &Path,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<UnixStream, HttpError> {
    let context = path.display().to_string();
    let failed = |source| HttpError::Io {
        context: context.clone(),
        source,
    };
    // SAFETY: a zeroed `sockaddr_un` is valid, and the path is checked to fit with its terminator.
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as _;
    let bytes = path.as_os_str().as_bytes();
    if bytes.len() >= address.sun_path.len() {
        return Err(failed(std::io::ErrorKind::InvalidInput.into()));
    }
    for (slot, byte) in address.sun_path.iter_mut().zip(bytes) {
        *slot = *byte as _;
    }
    // SAFETY: a new descriptor, owned by `OwnedFd` at once.
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if raw < 0 {
        return Err(failed(std::io::Error::last_os_error()));
    }
    let socket = unsafe { OwnedFd::from_raw_fd(raw) };
    let length = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    let mut pause = Duration::from_millis(5);
    // SAFETY: `address` outlives each call and `length` is its size.
    while unsafe { libc::connect(socket.as_raw_fd(), (&raw const address).cast(), length) } != 0 {
        let error = std::io::Error::last_os_error();
        if !matches!(
            error.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
        ) {
            return Err(failed(error));
        }
        if cancelled() {
            return Err(HttpError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(HttpError::Timeout);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(FIRST_SLICE);
    }
    let stream = UnixStream::from(socket);
    stream.set_nonblocking(false).map_err(failed)?;
    Ok(stream)
}

fn connect(
    policy: &Policy,
    req: &HttpRequest,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Conn, String), HttpError> {
    match (&req.socket, &req.host) {
        (Some(sock), None) => {
            let p = Path::new(sock);
            if !policy.unix_sockets.iter().any(|allowed| allowed == p) {
                return Err(HttpError::Refused(format!("socket `{sock}` is not allow-listed")));
            }
            Ok((Conn::Unix(connect_unix(p, deadline, cancelled)?), "localhost".into()))
        }
        (None, Some(host)) => {
            let addr = host
                .to_socket_addrs()
                .map_err(io_error(host.as_str()))?
                .find(|a| a.ip().is_loopback())
                .ok_or_else(|| HttpError::Refused(format!("host `{host}` is not a loopback address")))?;
            let budget = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            Ok((
                Conn::Tcp(TcpStream::connect_timeout(&addr, budget).map_err(io_error(host.as_str()))?),
                host.clone(),
            ))
        }
        _ => Err(HttpError::Refused(
            "exactly one of `socket` or `host` is required".into(),
        )),
    }
}

/// Performs the request, passing body bytes to `on_body` (return `false` to stop early).
/// Returns the response head. `cancelled` is polled between reads.
pub fn request(
    policy: &Policy,
    req: &HttpRequest,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
    on_body: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<Head, HttpError> {
    if !req.path.starts_with('/') || req.path.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err(HttpError::Refused(
            "path must start with `/` and contain no whitespace".into(),
        ));
    }
    let method = req.method.to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "DELETE" | "HEAD" | "PATCH") {
        return Err(HttpError::Refused(format!("method `{method}` is not allowed")));
    }
    let left = |deadline: Instant| deadline.saturating_duration_since(Instant::now());
    let wanted = req.timeout_ms.map(Duration::from_millis).unwrap_or(left(deadline));
    let deadline = deadline.min(Instant::now() + wanted);
    let (mut conn, host) = connect(policy, req, deadline, cancelled)?;
    conn.set_write_timeout(left(deadline));

    let body = req.body.as_deref().unwrap_or("");
    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n",
        req.path
    );
    for (k, v) in &req.headers {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "connection" | "content-length" | "transfer-encoding"
        ) || k.contains(['\r', '\n', ':'])
            || v.contains(['\r', '\n'])
        {
            continue;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() || matches!(method.as_str(), "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    conn.write_all(head.as_bytes())
        .and_then(|_| conn.write_all(body.as_bytes()))
        .map_err(io_error("write"))?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let body_start = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if raw.len() > MAX_HEAD_BYTES {
            return Err(HttpError::Malformed("response head too large"));
        }
        let n = read_some(&mut conn, &mut buf, deadline, cancelled)?;
        if n == 0 {
            return Err(HttpError::Truncated("before the response head"));
        }
        raw.extend_from_slice(&buf[..n]);
    };
    let text = String::from_utf8_lossy(&raw[..body_start]).into_owned();
    let mut lines = text.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(HttpError::Malformed("malformed status line"))?;
    let headers: BTreeMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let leftover = raw[body_start..].to_vec();

    if method != "HEAD" && status != 204 && status != 304 {
        let mut source = Source {
            conn: &mut conn,
            pending: leftover,
            deadline,
            cancelled,
        };
        if chunked {
            decode_chunked(&mut source, on_body)?;
        } else {
            let length = headers.get("content-length").and_then(|v| v.parse::<u64>().ok());
            source.pump(length, on_body)?;
        }
    }
    Ok(Head { status, headers })
}

fn read_some(
    conn: &mut Conn,
    buf: &mut [u8],
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<usize, HttpError> {
    let mut slice = FIRST_SLICE;
    loop {
        if cancelled() {
            return Err(HttpError::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(HttpError::Timeout);
        }
        conn.set_read_timeout(left.min(slice));
        match conn.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                slice = (slice * 2).min(IDLE_SLICE);
            }
            Err(e) => return Err(io_error("read")(e)),
        }
    }
}

struct Source<'a> {
    conn: &'a mut Conn,
    pending: Vec<u8>,
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
}

impl Source<'_> {
    fn fill(&mut self) -> Result<bool, HttpError> {
        let mut buf = [0u8; 16 * 1024];
        let n = read_some(self.conn, &mut buf, self.deadline, self.cancelled)?;
        self.pending.extend_from_slice(&buf[..n]);
        Ok(n > 0)
    }

    /// Forwards the body until EOF, or until `length` bytes when the reply declared one.
    fn pump(&mut self, length: Option<u64>, on_body: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), HttpError> {
        let mut left = length.unwrap_or(u64::MAX);
        loop {
            let mut data = std::mem::take(&mut self.pending);
            data.truncate(data.len().min(usize::try_from(left).unwrap_or(usize::MAX)));
            left -= data.len() as u64;
            if !data.is_empty() && !on_body(&data) {
                return Ok(());
            }
            if left == 0 {
                return Ok(());
            }
            if !self.fill()? {
                return match length {
                    Some(_) => Err(HttpError::Truncated("before the whole body arrived")),
                    None => Ok(()),
                };
            }
        }
    }

    fn take_line(&mut self) -> Result<String, HttpError> {
        loop {
            if let Some(pos) = self.pending.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.pending[..pos]).into_owned();
                self.pending.drain(..pos + 2);
                return Ok(line);
            }
            if self.pending.len() > 1024 {
                return Err(HttpError::Malformed("chunk line too long"));
            }
            if !self.fill()? {
                return Err(HttpError::Truncated("before the last chunk"));
            }
        }
    }
}

fn decode_chunked(src: &mut Source<'_>, on_body: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), HttpError> {
    loop {
        let line = src.take_line()?;
        let size = usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| HttpError::Malformed("bad chunk size"))?;
        if size == 0 {
            return Ok(());
        }
        let mut remaining = size;
        while remaining > 0 {
            if src.pending.is_empty() && !src.fill()? {
                return Err(HttpError::Truncated("mid-chunk"));
            }
            let take = remaining.min(src.pending.len());
            let piece: Vec<u8> = src.pending.drain(..take).collect();
            remaining -= take;
            if !on_body(&piece) {
                return Ok(());
            }
        }
        // Trailing CRLF after the chunk data.
        src.take_line()?;
    }
}

pub fn request_body(
    policy: &Policy,
    req: &HttpRequest,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Head, Vec<u8>, bool), HttpError> {
    request_body_within(MAX_BODY_BYTES, policy, req, deadline, cancelled)
}

/// [`request_body`] keeping at most `limit` bytes.
pub(super) fn request_body_within(
    limit: usize,
    policy: &Policy,
    req: &HttpRequest,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(Head, Vec<u8>, bool), HttpError> {
    let mut body = Vec::new();
    let mut truncated = false;
    let head = request(policy, req, deadline, cancelled, &mut |data| {
        let room = limit.saturating_sub(body.len());
        body.extend_from_slice(&data[..data.len().min(room)]);
        truncated |= data.len() > room;
        !truncated
    })?;
    Ok((head, body, truncated))
}

#[cfg(test)]
#[path = "http_test.rs"]
mod tests;
