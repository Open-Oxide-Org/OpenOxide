//! An Engine API that answers from a table and records what it was asked.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

type Route = dyn Fn(&str, &str) -> (u16, Vec<u8>) + Send + Sync;

#[derive(Clone)]
pub struct Request {
    /// `METHOD /path?query`, without the API version prefix.
    pub line: String,
    pub headers: String,
    pub body: String,
}

pub struct FakeDaemon {
    directory: tempfile::TempDir,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl FakeDaemon {
    pub fn start(route: impl Fn(&str, &str) -> (u16, Vec<u8>) + Send + Sync + 'static) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(directory.path().join("docker.sock")).unwrap();
        let requests: Arc<Mutex<Vec<Request>>> = Default::default();
        let (seen, route) = (requests.clone(), Arc::new(route) as Arc<Route>);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle(stream, seen.clone(), route.clone()));
            }
        });
        Self { directory, requests }
    }

    pub fn cli(&self) -> oxos::docker::DockerCli {
        let socket = self.directory.path().join("docker.sock");
        oxos::docker::DockerCli::new_local().with_api_socket(socket.to_str().unwrap())
    }

    /// Every request but the version negotiation.
    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    pub fn lines(&self) -> Vec<String> {
        self.requests().into_iter().map(|request| request.line).collect()
    }
}

async fn handle(mut stream: UnixStream, seen: Arc<Mutex<Vec<Request>>>, route: Arc<Route>) {
    let mut raw = Vec::new();
    let (head, body) = loop {
        let mut buffer = [0; 4096];
        let Ok(read @ 1..) = stream.read(&mut buffer).await else {
            return;
        };
        raw.extend_from_slice(&buffer[..read]);
        let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let length = head
            .to_ascii_lowercase()
            .lines()
            .find_map(|line| line.strip_prefix("content-length: ").map(str::to_owned))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        if raw.len() >= end + 4 + length {
            break (head, String::from_utf8_lossy(&raw[end + 4..]).into_owned());
        }
    };
    let mut words = head.split_whitespace();
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    let (status, payload) = if target == "/version" {
        (200, br#"{"ApiVersion":"1.52"}"#.to_vec())
    } else {
        let target = target.strip_prefix("/v1.52").unwrap_or(target);
        seen.lock().unwrap().push(Request {
            line: format!("{method} {target}"),
            headers: head.to_ascii_lowercase(),
            body,
        });
        route(method, target)
    };
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&payload).await;
}
