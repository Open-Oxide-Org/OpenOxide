use super::{exec::Policy, http};
use http::HttpError;
use os::docker::DockerCli;
use os::docker::handles::containers::ContainerSocketExecStream;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::{Duration, Instant};
use wasm_monitor::docker_stats::{Container, Details, Reading, decode};

#[derive(Debug, thiserror::Error)]
pub enum DockerError {
    #[error(transparent)]
    Http(#[from] HttpError),
    /// Docker answered, but not with something usable.
    #[error("{0}")]
    Reply(String),
    #[error("no Docker socket is available")]
    NoSocket,
    #[error("Docker did not start the shell in time")]
    ShellTimeout,
    #[error("{0}")]
    Shell(String),
}

/// One list holds every container's labels and mounts, so it outgrows any other reply.
const MAX_LIST_BYTES: usize = 8 << 20;

pub fn list(
    policy: &Policy,
    include_stopped: bool,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(String, Vec<Container>), DockerError> {
    let path = if include_stopped {
        "/containers/json?all=true"
    } else {
        "/containers/json"
    };
    let mut error = DockerError::NoSocket;
    for socket in &policy.unix_sockets {
        let Some(socket) = socket.to_str() else {
            continue;
        };
        if cancelled() || Instant::now() >= deadline {
            break;
        }
        match get_within(MAX_LIST_BYTES, policy, socket, path.to_string(), deadline, cancelled) {
            Ok((head, body, truncated)) => {
                let containers = decode(head.status, truncated, &body).map_err(DockerError::Reply)?;
                return Ok((socket.into(), containers));
            }
            Err(reason) => error = reason,
        }
    }
    Err(error)
}

/// Opens an interactive `shell` in `container` through the first configured socket that exists.
pub async fn exec_shell(
    policy: &Policy,
    container: &str,
    shell: &str,
    cols: u16,
    rows: u16,
) -> Result<ContainerSocketExecStream, DockerError> {
    let socket = policy
        .unix_sockets
        .iter()
        .find(|socket| Path::new(socket).exists())
        .and_then(|socket| socket.to_str())
        .ok_or(DockerError::NoSocket)?;
    let cli = DockerCli::new_local();
    let containers = cli.containers();
    let open = containers
        .socket_stream(container)
        .socket_path(socket)
        .cmd([shell])
        .size(cols, rows)
        .default_utf8_locale()
        .connect();
    tokio::time::timeout(Duration::from_secs(10), open)
        .await
        .map_err(|_| DockerError::ShellTimeout)?
        .map_err(|e| DockerError::Shell(e.to_string()))
}

/// Whether `ids` (names or id prefixes) picks this container.
pub fn selected(container: &Container, ids: &[String]) -> bool {
    ids.iter().any(|id| {
        (!id.is_empty() && container.id.starts_with(id))
            || container.names.iter().any(|name| name.trim_start_matches('/') == id)
    })
}

/// An immediate reading and, given the `previous` one, the stats line comparing them.
/// `None` when the container is gone.
pub fn reading_line(
    policy: &Policy,
    socket: &str,
    container: &Container,
    details: &Details,
    previous: Option<&Reading>,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<(Reading, Option<String>)>, DockerError> {
    let path = container.reading_path().map_err(DockerError::Reply)?;
    let (head, body, truncated) = get(policy, socket, path, deadline, cancelled)?;
    container
        .reading_line(head.status, truncated, &body, details, previous)
        .map_err(DockerError::Reply)
}

/// The container's counters right now, or `None` when it is gone.
pub fn reading(
    policy: &Policy,
    socket: &str,
    container: &Container,
    deadline: Instant,
) -> Result<Option<Reading>, DockerError> {
    let path = container.reading_path().map_err(DockerError::Reply)?;
    let (head, body, truncated) = get(policy, socket, path, deadline, &|| false)?;
    container
        .reading(head.status, truncated, &body)
        .map_err(DockerError::Reply)
}

/// `GET /containers/{id}/json`, decoded as `T`.
pub fn inspect<T: DeserializeOwned>(
    policy: &Policy,
    socket: &str,
    container: &Container,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<T, DockerError> {
    let path = format!("/containers/{}/json", container.id);
    let (head, body, truncated) = get(policy, socket, path, deadline, cancelled)?;
    decode(head.status, truncated, &body).map_err(DockerError::Reply)
}

/// `GET /networks/{name}`, decoded as `T`.
pub fn network<T: DeserializeOwned>(
    policy: &Policy,
    socket: &str,
    name: &str,
    deadline: Instant,
) -> Result<T, DockerError> {
    let (head, body, truncated) = get(policy, socket, format!("/networks/{name}"), deadline, &|| false)?;
    decode(head.status, truncated, &body).map_err(DockerError::Reply)
}

fn get(
    policy: &Policy,
    socket: &str,
    path: String,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(http::Head, Vec<u8>, bool), DockerError> {
    get_within(http::MAX_BODY_BYTES, policy, socket, path, deadline, cancelled)
}

fn get_within(
    limit: usize,
    policy: &Policy,
    socket: &str,
    path: String,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<(http::Head, Vec<u8>, bool), DockerError> {
    if cancelled() {
        return Err(HttpError::Cancelled.into());
    }
    if Instant::now() >= deadline {
        return Err(HttpError::Timeout.into());
    }
    let request = http::HttpRequest {
        socket: Some(socket.into()),
        host: None,
        method: "GET".into(),
        path,
        headers: Default::default(),
        body: None,
        timeout_ms: Some(Duration::from_secs(3).as_millis() as u64),
    };
    Ok(http::request_body_within(limit, policy, &request, deadline, cancelled)?)
}
