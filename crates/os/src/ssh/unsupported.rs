//! Stand-in for the russh client when the `ssh` feature is off: connecting fails, and no session
//! value can exist, so everything that takes one is unreachable.

use crate::exec::{ExecError, ExecResult, ExecStreamEvent, SshAuth, SshHostKey};
use std::time::Duration;
use tokio::sync::mpsc;

pub enum RusshSession {}

impl RusshSession {
    pub fn is_closed(&self) -> bool {
        match *self {}
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerHostKey {
    pub fingerprint: String,
    pub openssh_key: String,
}

fn unsupported() -> ExecError {
    ExecError::Ssh("this build has no SSH client (the `ssh` feature is off)".into())
}

pub async fn connect_russh(
    _host: &str,
    _port: u16,
    _username: &str,
    _auth: &SshAuth,
    _host_key: &SshHostKey,
    _connect_timeout: Duration,
) -> ExecResult<RusshSession> {
    Err(unsupported())
}

pub async fn capture_host_key(_host: &str, _port: u16, _connect_timeout: Duration) -> ExecResult<ServerHostKey> {
    Err(unsupported())
}

pub async fn capture_host_key_fingerprint(_host: &str, _port: u16, _connect_timeout: Duration) -> ExecResult<String> {
    Err(unsupported())
}

pub async fn execute_russh_cmd_stream(
    session: &RusshSession,
    _command: &str,
    _stdin: &[u8],
    _stream: Option<&mpsc::Sender<ExecStreamEvent>>,
) -> ExecResult<(u32, Vec<u8>, Vec<u8>)> {
    match *session {}
}
