//! `DockerApi::get_bounded` against a socket that replies with fixed bytes.

use std::os::fd::AsRawFd;
use std::time::Duration;

use oxos::docker::{DockerApi, DockerError, DockerReply};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;

/// Answers one request with `reply`, then hangs up, or with `hold` waits for the client to.
async fn serve(reply: Vec<u8>, hold: bool) -> (tempfile::TempDir, DockerApi, tokio::task::JoinHandle<String>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0u8; 4096];
        let read = stream.read(&mut request).await.unwrap();
        // A client that has read enough may already be gone.
        let _ = stream.write_all(&reply).await;
        if hold {
            let mut rest = [0u8; 64];
            while stream.read(&mut rest).await.is_ok_and(|n| n > 0) {}
        }
        String::from_utf8_lossy(&request[..read]).into_owned()
    });
    let api = DockerApi::new(path.to_str().unwrap());
    (dir, api, server)
}

async fn fetch(reply: &str, limit: usize) -> Result<DockerReply, DockerError> {
    let (_dir, api, _server) = serve(reply.into(), false).await;
    api.get_bounded("/containers/json", limit).await
}

#[tokio::test]
async fn the_path_is_sent_unversioned_and_any_status_is_returned() {
    let (_dir, api, server) = serve(
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\nnope".to_vec(),
        false,
    )
    .await;
    let reply = api.get_bounded("/containers/json?all=true", 64).await.unwrap();
    assert_eq!(
        (reply.status, reply.body.as_slice(), reply.truncated),
        (404, &b"nope"[..], false)
    );
    assert!(
        server
            .await
            .unwrap()
            .starts_with("GET /containers/json?all=true HTTP/1.1\r\n")
    );
}

#[tokio::test]
async fn a_body_is_kept_up_to_the_limit() {
    for limit in [1 << 20, 8 << 20] {
        for (length, truncated) in [(limit, false), (limit + 1, true)] {
            let mut reply = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n").into_bytes();
            reply.resize(reply.len() + length, b'x');
            let (_dir, api, _server) = serve(reply, false).await;
            let reply = api.get_bounded("/", limit).await.unwrap();
            assert_eq!((reply.body.len(), reply.truncated), (limit, truncated));
        }
    }
}

#[tokio::test]
async fn a_chunked_body_is_decoded() {
    let reply = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
    assert_eq!(fetch(reply, 64).await.unwrap().body, b"abcde");
}

#[tokio::test]
async fn a_reply_cut_short_or_malformed_is_an_error() {
    let oversized = format!("HTTP/1.1 200 OK\r\nX-Big: {}\r\n\r\n", "a".repeat(64 * 1024));
    for reply in [
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab",
        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc",
        "HTTP/1.1 200",
        "",
        "nonsense\r\n\r\n",
        oversized.as_str(),
    ] {
        let result = fetch(reply, 64).await;
        assert!(result.is_err(), "{reply:.80?}: {result:?}");
    }
}

#[tokio::test]
async fn giving_up_on_a_silent_daemon_closes_the_socket() {
    let (_dir, api, server) = serve(Vec::new(), true).await;
    let waited = tokio::time::timeout(Duration::from_millis(200), api.get_bounded("/", 64)).await;
    assert!(waited.is_err());
    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("the connection was never closed")
        .unwrap();
}

#[tokio::test]
async fn a_daemon_that_stopped_accepting_cannot_hold_a_request_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("engine.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _queued = std::os::unix::net::UnixStream::connect(&path).unwrap();
    let api = DockerApi::new(path.to_str().unwrap());
    let started = std::time::Instant::now();
    let result = tokio::time::timeout(Duration::from_millis(300), api.get_bounded("/", 64)).await;
    assert!(!matches!(result, Ok(Ok(_))), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(3));
}
