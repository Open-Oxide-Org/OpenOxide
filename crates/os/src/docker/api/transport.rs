use super::super::DockerError;
use super::API_VERSION;
use super::socket::DockerSocket;
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::upgrade::Upgraded;
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use tokio::sync::{OnceCell, mpsc};

const MAX_BOUNDED_HEAD_BYTES: usize = 32 * 1024;

/// A reply read by [`DockerApi::get_bounded`].
#[derive(Debug)]
pub struct DockerReply {
    pub status: u16,
    pub body: Vec<u8>,
    /// The daemon had more to say than the limit allowed.
    pub truncated: bool,
}

#[derive(Clone, Debug)]
pub struct DockerApi {
    socket: DockerSocket,
    api_version: Arc<OnceCell<String>>,
}

impl DockerApi {
    pub fn new(socket_path: impl Into<String>) -> Self {
        Self::over(DockerSocket::Unix(socket_path.into()))
    }

    pub fn over(socket: DockerSocket) -> Self {
        Self {
            socket,
            api_version: Arc::new(OnceCell::new()),
        }
    }

    /// Negotiates the Engine API version once per client connection.
    ///
    /// The daemon may be older than the version this client targets (Docker 25
    /// caps at v1.44, for example), and it rejects requests above its maximum.
    /// `/version` is answered unversioned, and the result is clamped to the
    /// highest version this client's mappings were written against.
    async fn api_version(&self) -> String {
        self.api_version
            .get_or_init(|| async {
                match self.send("GET", "/version", None, "application/json", None).await {
                    Ok(payload) => serde_json::from_slice::<serde_json::Value>(&payload)
                        .ok()
                        .and_then(|value| value.get("ApiVersion")?.as_str().map(str::to_owned))
                        .map(|version| clamp_api_version(&version))
                        .unwrap_or_else(|| API_VERSION.to_string()),
                    Err(_) => API_VERSION.to_string(),
                }
            })
            .await
            .clone()
    }

    pub async fn request(&self, method: &str, path: &str, body: Option<Bytes>) -> Result<Bytes, DockerError> {
        self.request_with_type(method, path, body, "application/json").await
    }

    pub async fn request_with_auth(
        &self,
        method: &str,
        path: &str,
        body: Option<Bytes>,
        auth: Option<&str>,
    ) -> Result<Bytes, DockerError> {
        self.request_with_type_and_auth(method, path, body, "application/json", auth)
            .await
    }

    pub async fn request_with_type(
        &self,
        method: &str,
        path: &str,
        body: Option<Bytes>,
        content_type: &str,
    ) -> Result<Bytes, DockerError> {
        self.request_with_type_and_auth(method, path, body, content_type, None)
            .await
    }

    pub(crate) async fn request_with_type_and_auth(
        &self,
        method: &str,
        path: &str,
        body: Option<Bytes>,
        content_type: &str,
        auth: Option<&str>,
    ) -> Result<Bytes, DockerError> {
        let uri = format!("/{}{path}", self.api_version().await);
        self.send(method, &uri, body, content_type, auth).await
    }

    async fn send(
        &self,
        method: &str,
        uri: &str,
        body: Option<Bytes>,
        content_type: &str,
        auth: Option<&str>,
    ) -> Result<Bytes, DockerError> {
        let stream = self.socket.connect().await?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("Host", "docker")
            .header("Content-Type", content_type);
        if let Some(auth) = auth {
            request = request.header("X-Registry-Auth", auth);
        }
        let request = request
            .body(http_body_util::Full::new(body.unwrap_or_default()).boxed())
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let status = response.status();
        let payload = response
            .into_body()
            .collect()
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?
            .to_bytes();
        if !status.is_success() && status != StatusCode::NO_CONTENT {
            return Err(DockerError::DockerApi {
                status: status.as_u16(),
                message: format!(
                    "Docker API {method} {uri} returned {status}: {}",
                    String::from_utf8_lossy(&payload).trim()
                ),
            });
        }
        Ok(payload)
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T, DockerError> {
        crate::docker::decode(self.request("GET", path, None).await?)
    }

    /// `GET`s the unversioned `path`, keeping at most `limit` body bytes, whatever the status.
    ///
    /// The connection is driven by the returned future, so dropping it (a timeout or a caller that
    /// went away) closes the socket.
    pub async fn get_bounded(&self, path: &str, limit: usize) -> Result<DockerReply, DockerError> {
        let failed = |e: hyper::Error| DockerError::Docker(e.to_string());
        let stream = self.socket.connect().await?;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .max_buf_size(MAX_BOUNDED_HEAD_BYTES)
            .handshake(TokioIo::new(stream))
            .await
            .map_err(failed)?;
        let request = Request::get(path)
            .header("Host", "docker")
            .header("Connection", "close")
            .body(http_body_util::Empty::<Bytes>::new())
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let read = async {
            let response = sender.send_request(request).await.map_err(failed)?;
            let status = response.status().as_u16();
            let mut incoming = response.into_body();
            let (mut body, mut truncated) = (Vec::new(), false);
            while !truncated && let Some(frame) = incoming.frame().await {
                if let Ok(data) = frame.map_err(failed)?.into_data() {
                    let room = limit - body.len();
                    truncated = data.len() > room;
                    body.extend_from_slice(&data[..data.len().min(room)]);
                }
            }
            Ok(DockerReply {
                status,
                body,
                truncated,
            })
        };
        tokio::pin!(read);
        tokio::select! {
            biased;
            result = &mut read => result,
            closed = connection => {
                closed.map_err(failed)?;
                read.await
            }
        }
    }

    /// `POST`s `body` and takes over the connection, as `exec` start and container attach do.
    pub async fn upgrade(&self, path: &str, body: Bytes) -> Result<TokioIo<Upgraded>, DockerError> {
        let uri = format!("/{}{path}", self.api_version().await);
        let stream = self.socket.connect().await?;
        let (mut client, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        });
        let request = Request::builder()
            .method("POST")
            .uri(&uri)
            .header("Host", "docker")
            .header("Content-Type", "application/json")
            .header("Connection", "Upgrade")
            .header("Upgrade", "tcp")
            .body(http_body_util::Full::new(body))
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let response = client
            .send_request(request)
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let status = response.status();
        if status != StatusCode::SWITCHING_PROTOCOLS {
            let payload = response.into_body().collect().await.map(|body| body.to_bytes());
            return Err(DockerError::DockerApi {
                status: status.as_u16(),
                message: format!(
                    "Docker API POST {uri} returned {status}: {}",
                    String::from_utf8_lossy(&payload.unwrap_or_default()).trim()
                ),
            });
        }
        hyper::upgrade::on(response)
            .await
            .map(TokioIo::new)
            .map_err(|e| DockerError::Docker(e.to_string()))
    }

    pub async fn request_stream(
        &self,
        method: &str,
        path: &str,
        body: Option<Bytes>,
        sender: mpsc::Sender<crate::docker::DockerStreamEvent>,
    ) -> Result<u16, DockerError> {
        self.request_stream_with_type(method, path, body, "application/json", sender)
            .await
    }

    pub async fn request_stream_with_type(
        &self,
        method: &str,
        path: &str,
        body: Option<Bytes>,
        content_type: &str,
        sender: mpsc::Sender<crate::docker::DockerStreamEvent>,
    ) -> Result<u16, DockerError> {
        self.request_stream_with_auth(method, path, body, content_type, None, sender)
            .await
    }

    pub(crate) async fn request_stream_with_auth(
        &self,
        method: &str,
        path: &str,
        body: Option<Bytes>,
        content_type: &str,
        auth: Option<&str>,
        sender: mpsc::Sender<crate::docker::DockerStreamEvent>,
    ) -> Result<u16, DockerError> {
        let stream = self.socket.connect().await?;
        let (mut client, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let uri = format!("/{}{path}", self.api_version().await);
        let mut request = Request::builder()
            .method(method)
            .uri(&uri)
            .header("Host", "docker")
            .header("Content-Type", content_type);
        if let Some(auth) = auth {
            request = request.header("X-Registry-Auth", auth);
        }
        let request = request
            .body(http_body_util::Full::new(body.unwrap_or_default()).boxed())
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let response = client
            .send_request(request)
            .await
            .map_err(|e| DockerError::Docker(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let payload = response.into_body().collect().await.map(|body| body.to_bytes());
            return Err(DockerError::DockerApi {
                status: status.as_u16(),
                message: format!(
                    "Docker API {method} {uri} returned {status}: {}",
                    String::from_utf8_lossy(&payload.unwrap_or_default()).trim()
                ),
            });
        }
        let mut body = response.into_body();
        let mut buffered = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|e| DockerError::Docker(e.to_string()))?;
            if let Ok(data) = frame.into_data() {
                buffered.extend_from_slice(&data);
                while let Some((kind, payload, consumed)) = multiplex_frame(&buffered) {
                    let event = if kind == 2 {
                        crate::docker::DockerStreamEvent::Stderr(payload.to_vec())
                    } else {
                        crate::docker::DockerStreamEvent::Stdout(payload.to_vec())
                    };
                    if sender.send(event).await.is_err() {
                        return Ok(status.as_u16());
                    }
                    buffered.drain(..consumed);
                }
                if buffered.len() >= 8 && !looks_multiplexed(&buffered) {
                    let raw = std::mem::take(&mut buffered);
                    if sender
                        .send(crate::docker::DockerStreamEvent::Stdout(raw))
                        .await
                        .is_err()
                    {
                        return Ok(status.as_u16());
                    }
                }
            }
        }
        if !buffered.is_empty() {
            let _ = sender.send(crate::docker::DockerStreamEvent::Stdout(buffered)).await;
        }
        Ok(status.as_u16())
    }
}

fn clamp_api_version(server: &str) -> String {
    fn parse(value: &str) -> Option<(u32, u32)> {
        let (major, minor) = value.trim().trim_start_matches('v').split_once('.')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    }
    let Some(server) = parse(server) else {
        return API_VERSION.to_string();
    };
    let client = parse(API_VERSION).expect("API_VERSION is a valid version");
    if server < client {
        format!("v{}.{}", server.0, server.1)
    } else {
        API_VERSION.to_string()
    }
}

fn looks_multiplexed(data: &[u8]) -> bool {
    data.len() >= 8 && matches!(data[0], 0..=2) && data[1..4] == [0, 0, 0]
}

fn multiplex_frame(data: &[u8]) -> Option<(u8, &[u8], usize)> {
    if !looks_multiplexed(data) {
        return None;
    }
    let size = u32::from_be_bytes(data[4..8].try_into().ok()?) as usize;
    let end = 8usize.checked_add(size)?;
    (data.len() >= end).then(|| (data[0], &data[8..end], end))
}

#[cfg(test)]
#[path = "transport_test.rs"]
mod tests;
