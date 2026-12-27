//! Minimal HTTP/1.1 client for the Docker Engine socket and loopback services (Traefik API,
//! app health checks). One request per connection, hard time and size limits, body can be
//! streamed so `docker logs -f` style endpoints work under the invocation deadline.

use super::exec::Policy;
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{self, HeaderName, HeaderValue};
use hyper::http::uri::PathAndQuery;
use hyper::rt::ReadBufCursor;
use serde::Deserialize;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

pub const MAX_BODY_BYTES: usize = 1 << 20;
const MAX_HEAD_BYTES: usize = 32 * 1024;
const MAX_RESPONSE_HEADERS: usize = 1024;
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
    fn set_nonblocking(&self) -> std::io::Result<()> {
        match self {
            Conn::Unix(s) => s.set_nonblocking(true),
            Conn::Tcp(s) => s.set_nonblocking(true),
        }
    }

    fn fd(&self) -> RawFd {
        match self {
            Conn::Unix(s) => s.as_raw_fd(),
            Conn::Tcp(s) => s.as_raw_fd(),
        }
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

/// What the socket last did, seen from outside the connection that owns it.
#[derive(Default)]
struct SocketState {
    read_blocked: Cell<bool>,
    write_blocked: Cell<bool>,
    closed: Cell<bool>,
    failed: RefCell<Option<(&'static str, std::io::Error)>>,
}

/// A non-blocking socket as `hyper` sees it; [`Driver`] waits for readiness instead of a reactor.
struct Socket {
    conn: Conn,
    state: Rc<SocketState>,
}

impl Socket {
    fn attempt<T>(
        &mut self,
        context: &'static str,
        blocked: fn(&SocketState) -> &Cell<bool>,
        mut operation: impl FnMut(&mut Conn) -> std::io::Result<T>,
    ) -> Poll<std::io::Result<T>> {
        loop {
            match operation(&mut self.conn) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    blocked(&self.state).set(true);
                    return Poll::Pending;
                }
                Err(e) => {
                    let kind = e.kind();
                    self.state.failed.replace(Some((context, e)));
                    return Poll::Ready(Err(kind.into()));
                }
                Ok(done) => return Poll::Ready(Ok(done)),
            }
        }
    }
}

impl hyper::rt::Read for Socket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        mut into: ReadBufCursor<'_>,
    ) -> Poll<std::io::Result<()>> {
        let mut buf = [0u8; 16 * 1024];
        let room = into.remaining().min(buf.len());
        match self.attempt("read", |s| &s.read_blocked, |conn| conn.read(&mut buf[..room])) {
            Poll::Ready(Ok(n)) => {
                self.state.closed.set(n == 0 && room > 0);
                into.put_slice(&buf[..n]);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl hyper::rt::Write for Socket {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        self.attempt("write", |s| &s.write_blocked, |conn| conn.write(buf))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[derive(Default)]
struct Woken(AtomicBool);

impl Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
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
    let (conn, host) = connect(policy, req, deadline, cancelled)?;
    let message = message(req, &method, &host)?;
    conn.set_nonblocking().map_err(io_error("connect"))?;

    let state = Rc::new(SocketState::default());
    let socket = Socket {
        conn,
        state: state.clone(),
    };
    let mut driver = Driver {
        fd: socket.conn.fd(),
        state,
        woken: Arc::default(),
        deadline,
        cancelled,
    };
    let mut handshake = std::pin::pin!(
        http1::Builder::new()
            .title_case_headers(true)
            .max_buf_size(MAX_HEAD_BYTES)
            .max_headers(MAX_RESPONSE_HEADERS)
            .handshake(socket)
    );
    let (mut sender, connection) = driver
        .run(&mut None::<Pin<&mut std::future::Ready<()>>>, handshake.as_mut())?
        .map_err(|e| driver.failure(e, "before the response head"))?;
    let connection = std::pin::pin!(connection);
    // Emptied once it finishes, so it is never polled again.
    let mut connection = Some(connection);

    let response = std::pin::pin!(sender.send_request(message));
    let response = driver
        .run(&mut connection, response)?
        .map_err(|e| driver.failure(e, "before the response head"))?;
    let status = response.status().as_u16();
    let headers: BTreeMap<String, String> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            let value = String::from_utf8_lossy(v.as_bytes()).trim().to_string();
            (k.as_str().to_string(), value)
        })
        .collect();

    let mut body = response.into_body();
    loop {
        let next = std::pin::pin!(body.frame());
        let Some(frame) = driver.run(&mut connection, next)? else {
            break;
        };
        let frame = frame.map_err(|e| driver.failure(e, "before the whole body arrived"))?;
        if let Ok(data) = frame.into_data()
            && !data.is_empty()
            && !on_body(&data)
        {
            break;
        }
    }
    Ok(Head { status, headers })
}

/// The request as it goes out. Framing and `Host` headers are ours; a caller's are dropped, as is
/// any header that is not valid on the wire.
fn message(req: &HttpRequest, method: &str, host: &str) -> Result<hyper::Request<Full<Bytes>>, HttpError> {
    let refused = |what: &str| HttpError::Refused(format!("{what} is not valid in a request"));
    let target = PathAndQuery::try_from(req.path.as_str()).map_err(|_| refused("path"))?;
    let body = req.body.clone().unwrap_or_default();
    let length = body.len();
    let mut message = hyper::Request::new(Full::new(Bytes::from(body)));
    *message.method_mut() = method.parse().map_err(|_| refused("method"))?;
    *message.uri_mut() = target.into();
    let headers = message.headers_mut();
    headers.insert(header::HOST, HeaderValue::from_str(host).map_err(|_| refused("host"))?);
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    for (k, v) in &req.headers {
        let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_bytes(v.as_bytes()),
        ) else {
            continue;
        };
        if ![
            header::HOST,
            header::CONNECTION,
            header::CONTENT_LENGTH,
            header::TRANSFER_ENCODING,
        ]
        .contains(&name)
        {
            headers.append(name, value);
        }
    }
    if length > 0 || matches!(method, "POST" | "PUT" | "PATCH") {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    Ok(message)
}

/// Polls one exchange on the calling thread, so callers need no runtime and may be inside one.
struct Driver<'a> {
    fd: RawFd,
    state: Rc<SocketState>,
    woken: Arc<Woken>,
    deadline: Instant,
    cancelled: &'a dyn Fn() -> bool,
}

impl Driver<'_> {
    /// Runs `future` to completion while `connection` moves its bytes.
    fn run<C: Future, F: Future>(
        &mut self,
        connection: &mut Option<Pin<&mut C>>,
        mut future: Pin<&mut F>,
    ) -> Result<F::Output, HttpError> {
        let waker = Waker::from(self.woken.clone());
        let mut context = Context::from_waker(&waker);
        let mut slice = FIRST_SLICE;
        loop {
            if (self.cancelled)() {
                return Err(HttpError::Cancelled);
            }
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(HttpError::Timeout);
            }
            self.state.read_blocked.set(false);
            self.state.write_blocked.set(false);
            // A connection's error reaches `future` too.
            if let Some(running) = connection
                && running.as_mut().poll(&mut context).is_ready()
            {
                *connection = None;
            }
            if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return Ok(output);
            }
            if self.woken.0.swap(false, Ordering::AcqRel) {
                continue;
            }
            if self.wait(left.min(slice))? {
                slice = FIRST_SLICE;
            } else {
                slice = (slice * 2).min(IDLE_SLICE);
            }
        }
    }

    /// Whether the socket became ready within `limit`.
    fn wait(&self, limit: Duration) -> Result<bool, HttpError> {
        let mut events = 0;
        if self.state.read_blocked.get() {
            events |= libc::POLLIN;
        }
        if self.state.write_blocked.get() {
            events |= libc::POLLOUT;
        }
        let mut socket = libc::pollfd {
            fd: self.fd,
            events,
            revents: 0,
        };
        let millis = limit.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: one `pollfd`, alive for the call; the connection that owns `fd` outlives the driver's use.
        match unsafe { libc::poll(&mut socket, 1, millis) } {
            -1 => {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    Ok(false)
                } else {
                    Err(io_error("poll")(error))
                }
            }
            ready => Ok(ready > 0),
        }
    }

    /// `hyper`'s error in this module's terms.
    fn failure(&self, error: hyper::Error, stage: &'static str) -> HttpError {
        if let Some((context, source)) = self.state.failed.take() {
            return io_error(context)(source);
        }
        if error.is_parse_too_large() {
            HttpError::Malformed("response head too large")
        } else if error.is_parse_status() {
            HttpError::Malformed("malformed status line")
        } else if error.is_parse() {
            HttpError::Malformed("malformed response")
        } else if self.state.closed.get() || error.is_incomplete_message() {
            HttpError::Truncated(stage)
        } else {
            HttpError::Malformed("malformed response")
        }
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
