use std::cell::Cell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use host_runner::capabilities::exec::Policy;
use host_runner::capabilities::http::{self, HttpError, HttpRequest, MAX_BODY_BYTES};
use serde_json::{Value, json};

/// Reads one request with its declared body, so a reply never races the request.
fn read_request(stream: &mut impl Read) -> String {
    let mut request = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&request).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok())
                .unwrap_or(0);
            if body.len() >= length {
                return text;
            }
        }
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            return text;
        }
        request.extend_from_slice(&buf[..n]);
    }
}

/// Answers one connection with `parts`, pausing between them, then holds it open for `linger`.
fn serve_parts(parts: Vec<Vec<u8>>, linger: Duration) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket);
        for part in parts {
            // A client that has read enough may already be gone.
            if socket.write_all(&part).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(linger);
        request
    });
    (address, server)
}

fn serve(reply: impl Into<Vec<u8>>) -> (String, JoinHandle<String>) {
    serve_parts(vec![reply.into()], Duration::ZERO)
}

fn request(value: Value) -> HttpRequest {
    serde_json::from_value(value).unwrap()
}

fn get(host: &str) -> HttpRequest {
    request(json!({"host": host, "path": "/"}))
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn fetch(request: &HttpRequest) -> Result<(http::Head, Vec<u8>, bool), HttpError> {
    http::request_body(&Policy::default(), request, soon(), &|| false)
}

#[test]
fn decodes_chunked_and_plain_bodies() {
    let (host, server) = serve("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n");
    let (head, body, truncated) = fetch(&request(json!({"host": host, "path": "/x?a=1"}))).unwrap();
    assert_eq!((head.status, body.as_slice(), truncated), (200, &b"abcde"[..], false));
    assert!(server.join().unwrap().starts_with("GET /x?a=1 HTTP/1.1\r\n"));

    let (host, _server) =
        serve("HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\nX-Twice: a\r\nX-Twice:  b \r\n\r\nnope");
    let (head, body, _) = fetch(&get(&host)).unwrap();
    assert_eq!((head.status, body.as_slice()), (404, &b"nope"[..]));
    assert_eq!(head.headers["x-twice"], "b");

    // Without a declared length the body ends with the connection.
    let (host, _server) = serve("HTTP/1.1 200 OK\r\n\r\nto the end");
    assert_eq!(fetch(&get(&host)).unwrap().1, b"to the end");
}

#[test]
fn the_caller_cannot_override_framing_or_smuggle_headers() {
    let (host, server) = serve("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    let sent = request(json!({
        "host": host,
        "path": "/in",
        "method": "post",
        "body": "hello",
        "headers": {
            "Content-Type": "text/plain",
            "Host": "evil",
            "Content-Length": "999",
            "Transfer-Encoding": "chunked",
            "Connection": "keep-alive",
            "X-Bad": "a\r\nInjected: 1",
            "Bad Name": "1",
        },
    }));
    fetch(&sent).unwrap();
    let wire = server.join().unwrap();
    let (head, body) = wire.split_once("\r\n\r\n").unwrap();
    let mut lines: Vec<_> = head.split("\r\n").collect();
    assert_eq!(lines.remove(0), "POST /in HTTP/1.1");
    lines.sort_unstable();
    let host = format!("Host: {host}");
    assert_eq!(
        lines,
        [
            "Connection: close",
            "Content-Length: 5",
            "Content-Type: text/plain",
            host.as_str()
        ]
    );
    assert_eq!(body, "hello");
}

#[test]
fn only_methods_with_a_body_declare_an_empty_one() {
    for (method, declared) in [
        ("GET", false),
        ("DELETE", false),
        ("POST", true),
        ("PUT", true),
        ("PATCH", true),
    ] {
        let (host, server) = serve("HTTP/1.1 204 No Content\r\n\r\n");
        fetch(&request(json!({"host": host, "path": "/", "method": method}))).unwrap();
        let wire = server.join().unwrap();
        assert_eq!(wire.contains("Content-Length: 0"), declared, "{wire}");
    }
}

#[test]
fn replies_without_a_body_do_not_wait_for_one() {
    for (method, reply) in [
        ("HEAD", "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n"),
        ("GET", "HTTP/1.1 204 No Content\r\n\r\n"),
        ("GET", "HTTP/1.1 304 Not Modified\r\nContent-Length: 10\r\n\r\n"),
    ] {
        let (host, _server) = serve_parts(vec![reply.into()], Duration::from_millis(500));
        let (_, body, _) = fetch(&request(json!({"host": host, "path": "/", "method": method}))).unwrap();
        assert!(body.is_empty(), "{reply}");
    }
}

#[test]
fn a_body_is_kept_up_to_the_cap() {
    for (length, truncated) in [(MAX_BODY_BYTES, false), (MAX_BODY_BYTES + 1, true)] {
        let mut reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n").into_bytes();
        reply.resize(reply.len() + length, b'x');
        let (host, _server) = serve(reply);
        let (_, body, cut) = fetch(&get(&host)).unwrap();
        assert_eq!((body.len(), cut), (MAX_BODY_BYTES, truncated));
    }
}

#[test]
fn a_consumer_can_stop_an_endless_stream() {
    let parts = vec![
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
        b"5\r\nfirst\r\n".to_vec(),
    ];
    let (host, _server) = serve_parts(parts, Duration::from_secs(2));
    let started = Instant::now();
    let mut seen = Vec::new();
    let head = http::request(&Policy::default(), &get(&host), soon(), &|| false, &mut |data| {
        seen.extend_from_slice(data);
        false
    })
    .unwrap();
    assert_eq!((head.status, seen.as_slice()), (200, &b"first"[..]));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn a_silent_peer_is_bounded_by_the_request_timeout_and_by_cancellation() {
    let (host, _server) = serve_parts(Vec::new(), Duration::from_secs(3));
    let started = Instant::now();
    let limited = request(json!({"host": host, "path": "/", "timeout_ms": 200}));
    assert!(matches!(fetch(&limited), Err(HttpError::Timeout)));
    assert!(started.elapsed() < Duration::from_secs(1));

    let (host, _server) = serve_parts(Vec::new(), Duration::from_secs(3));
    let started = Instant::now();
    let polls = Cell::new(0);
    let result = http::request_body(&Policy::default(), &get(&host), soon(), &|| {
        polls.set(polls.get() + 1);
        started.elapsed() > Duration::from_millis(200)
    });
    assert!(matches!(result, Err(HttpError::Cancelled)));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(polls.get() < 20, "idle waiting must not spin: {}", polls.get());
}

#[test]
fn bad_replies_are_errors() {
    let oversized = format!("HTTP/1.1 200 OK\r\nX-Big: {}\r\n\r\n", "a".repeat(64 * 1024));
    for (reply, expected) in [
        (oversized.as_str(), "response head too large"),
        ("nonsense\r\n\r\n", "malformed"),
        (
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
            "malformed",
        ),
        ("", "connection closed before the response head"),
        ("HTTP/1.1 200", "connection closed before the response head"),
    ] {
        let (host, _server) = serve_parts(vec![reply.into()], Duration::ZERO);
        let error = fetch(&get(&host)).unwrap_err().to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }
}

#[test]
fn only_allow_listed_sockets_and_loopback_hosts_are_reached() {
    for (sent, expected) in [
        (json!({"socket": "/etc/passwd", "path": "/"}), "not allow-listed"),
        (json!({"host": "8.8.8.8:80", "path": "/"}), "not a loopback address"),
        (json!({"path": "/"}), "exactly one of"),
        (
            json!({"host": "127.0.0.1:1", "socket": "/x", "path": "/"}),
            "exactly one of",
        ),
        (json!({"host": "127.0.0.1:1", "path": "/ bad"}), "path"),
        (json!({"host": "127.0.0.1:1", "path": "relative"}), "path"),
        (
            json!({"host": "127.0.0.1:1", "path": "/", "method": "TRACE"}),
            "not allowed",
        ),
    ] {
        let result = fetch(&request(sent.clone()));
        let Err(HttpError::Refused(reason)) = result else {
            panic!("{sent}: {result:?}");
        };
        assert!(reason.contains(expected), "{sent}: {reason}");
    }
}

#[tokio::test]
async fn an_allow_listed_socket_answers_even_from_inside_a_runtime() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("engine.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let request = read_request(&mut socket);
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .unwrap();
        request
    });
    let policy = Policy {
        unix_sockets: vec![path.clone()],
        ..Default::default()
    };
    let sent = request(json!({"socket": path, "path": "/_ping"}));
    let (_, body, _) = http::request_body(&policy, &sent, soon(), &|| false).unwrap();
    assert_eq!(body, b"ok");
    assert!(server.join().unwrap().contains("Host: localhost\r\n"));
}
