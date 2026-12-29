//! What a deployment step on the host can fail with, and which of those failures a retry can help.

use os::exec::ExecError;
use thiserror::Error;

/// Only steps that are safe to run twice are listed, as these are the ones that are retried.
/// Each message is what the user reads in the deployment log.
#[derive(Debug, Error)]
pub enum DeployError {
    #[error("docker pull failed: {0}")]
    Pull(#[source] ExecError),
    #[error("docker push failed: {0}")]
    Push(#[source] ExecError),
    #[error("docker login failed: {0}")]
    Login(#[source] ExecError),
    #[error("git fetch failed: {0}")]
    Fetch(#[source] ExecError),
    #[error("docker inspect failed: {0}")]
    Inspect(#[source] ExecError),
    #[error("docker image inspect failed: {0}")]
    ImageInspect(#[source] ExecError),
    #[error("docker service inspect failed: {0}")]
    ServiceInspect(#[source] ExecError),
    #[error("docker service inspect of {name} failed: {source}")]
    NamedServiceInspect {
        name: String,
        #[source]
        source: ExecError,
    },
    #[error("The image is no longer on this server: {0}")]
    ImageGone(#[source] ExecError),
    #[error("Could not inspect the Postgres image {image}: {source}")]
    PostgresImage {
        image: String,
        #[source]
        source: ExecError,
    },
}

impl From<DeployError> for String {
    fn from(error: DeployError) -> Self {
        error.to_string()
    }
}

/// What a failed command said, or the error itself when it said nothing.
pub(crate) fn host_failure(error: &ExecError) -> String {
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
        other => other.to_string(),
    }
}

/// A command's failure as the message a task ends with.
pub trait HostResult<T> {
    fn host_err(self) -> Result<T, String>;
}

impl<T> HostResult<T> for Result<T, ExecError> {
    fn host_err(self) -> Result<T, String> {
        self.map_err(|error| host_failure(&error))
    }
}

/// Whether the network, the registry or the daemon failed in a way that may pass. A wrong
/// password, a missing image or a stalled transfer is not one of these.
pub fn is_transient(error: &ExecError) -> bool {
    let message = match error {
        ExecError::ChannelOpen(_) => return true,
        ExecError::Timeout { .. } | ExecError::StreamCancelled => return false,
        error => error.to_string().to_ascii_lowercase(),
    };
    [
        "connection reset",
        "connection refused",
        "connection timed out",
        "connection closed",
        "i/o timeout",
        "tls handshake timeout",
        "context deadline exceeded",
        "request canceled while waiting",
        "unexpected eof",
        "early eof",
        "the remote end hung up",
        "temporary failure",
        "could not resolve host",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway",
        "service unavailable",
        "temporarily unavailable",
        "toomanyrequests",
        "too many requests",
        "cannot connect to the docker daemon",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}
