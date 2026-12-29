use super::exec::Policy;
use os::docker::handles::containers::ContainerSocketExecStream;
use os::docker::{DockerApi, DockerCli, DockerReply};
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::{Duration, Instant};
use wasm_monitor::docker_stats::{Container, Details, Reading, decode};

#[derive(Debug, thiserror::Error)]
pub enum DockerError {
    #[error("timeout")]
    Timeout,
    #[error(transparent)]
    Transport(#[from] os::docker::DockerError),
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
const MAX_REPLY_BYTES: usize = 1 << 20;
/// The longest any one request is waited for, however much time its caller has left.
const REQUEST_LIMIT: Duration = Duration::from_secs(3);

pub async fn list(
    policy: &Policy,
    include_stopped: bool,
    deadline: Instant,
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
        if Instant::now() >= deadline {
            break;
        }
        match get(socket, path, MAX_LIST_BYTES, deadline).await {
            Ok(reply) => {
                let containers = decode(reply.status, reply.truncated, &reply.body).map_err(DockerError::Reply)?;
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
pub async fn reading_line(
    socket: &str,
    container: &Container,
    details: &Details,
    previous: Option<&Reading>,
    deadline: Instant,
) -> Result<Option<(Reading, Option<String>)>, DockerError> {
    let path = container.reading_path().map_err(DockerError::Reply)?;
    let reply = get(socket, &path, MAX_REPLY_BYTES, deadline).await?;
    container
        .reading_line(reply.status, reply.truncated, &reply.body, details, previous)
        .map_err(DockerError::Reply)
}

/// The container's counters right now, or `None` when it is gone.
pub async fn reading(socket: &str, container: &Container, deadline: Instant) -> Result<Option<Reading>, DockerError> {
    let path = container.reading_path().map_err(DockerError::Reply)?;
    let reply = get(socket, &path, MAX_REPLY_BYTES, deadline).await?;
    container
        .reading(reply.status, reply.truncated, &reply.body)
        .map_err(DockerError::Reply)
}

/// `GET /containers/{id}/json`, decoded as `T`.
pub async fn inspect<T: DeserializeOwned>(
    socket: &str,
    container: &Container,
    deadline: Instant,
) -> Result<T, DockerError> {
    let path = format!("/containers/{}/json", container.id);
    let reply = get(socket, &path, MAX_REPLY_BYTES, deadline).await?;
    decode(reply.status, reply.truncated, &reply.body).map_err(DockerError::Reply)
}

/// `GET /networks/{name}`, decoded as `T`.
pub async fn network<T: DeserializeOwned>(socket: &str, name: &str, deadline: Instant) -> Result<T, DockerError> {
    let reply = get(socket, &format!("/networks/{name}"), MAX_REPLY_BYTES, deadline).await?;
    decode(reply.status, reply.truncated, &reply.body).map_err(DockerError::Reply)
}

async fn get(socket: &str, path: &str, limit: usize, deadline: Instant) -> Result<DockerReply, DockerError> {
    let until = deadline.min(Instant::now() + REQUEST_LIMIT);
    if Instant::now() >= until {
        return Err(DockerError::Timeout);
    }
    let api = DockerApi::new(socket);
    let reply = tokio::time::timeout_at(until.into(), api.get_bounded(path, limit))
        .await
        .map_err(|_| DockerError::Timeout)??;
    Ok(reply)
}
