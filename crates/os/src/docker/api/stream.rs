//! What the Engine reports inside a successful response: multiplexed output and JSON error lines.

use super::DockerApi;
use crate::docker::{DockerError, DockerResult, DockerStreamEvent};
use bytes::Bytes;
use tokio::sync::mpsc;

/// Splits a complete logs or exec body into stdout and stderr. A body that is not framed
/// throughout is a TTY's raw output and is all stdout.
pub fn demux(payload: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (mut stdout, mut stderr, mut rest) = (Vec::new(), Vec::new(), payload);
    while !rest.is_empty() {
        let frame = (rest.len() >= 8 && rest[0] <= 2 && rest[1..4] == [0, 0, 0]).then(|| {
            let size = u32::from_be_bytes([rest[4], rest[5], rest[6], rest[7]]) as usize;
            rest.get(8..8 + size)
        });
        let Some(Some(data)) = frame else {
            return (payload.to_vec(), Vec::new());
        };
        if rest[0] == 2 {
            stderr.extend_from_slice(data);
        } else {
            stdout.extend_from_slice(data);
        }
        rest = &rest[8 + data.len()..];
    }
    (stdout, stderr)
}

/// Pull, push and build answer 200 and then report failure as an `error` line.
pub fn check_error_lines(payload: &[u8]) -> DockerResult<()> {
    for line in payload.split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(message) = value["error"]
            .as_str()
            .or_else(|| value["errorDetail"]["message"].as_str())
        {
            return Err(DockerError::CommandFailed {
                code: None,
                stderr: message.to_owned(),
            });
        }
    }
    Ok(())
}

/// Forwards a JSON progress stream and fails if any of its lines carried an error.
pub async fn request_checked(
    api: &DockerApi,
    path: &str,
    body: Option<Bytes>,
    content_type: &str,
    auth: Option<&str>,
    sender: mpsc::Sender<DockerStreamEvent>,
) -> DockerResult<u16> {
    let (tx, mut rx) = mpsc::channel(16);
    let request = api.request_stream_with_auth("POST", path, body, content_type, auth, tx);
    let forward = async move {
        let mut line = Vec::new();
        let mut failure = Ok(());
        while let Some(event) = rx.recv().await {
            let (DockerStreamEvent::Stdout(data) | DockerStreamEvent::Stderr(data)) = &event;
            line.extend_from_slice(data);
            if let Some(end) = line.iter().rposition(|byte| *byte == b'\n') {
                let complete = line.drain(..=end).collect::<Vec<_>>();
                failure = failure.and(check_error_lines(&complete));
            }
            if sender.send(event).await.is_err() {
                break;
            }
        }
        failure.and(check_error_lines(&line))
    };
    let (status, failure) = tokio::join!(request, forward);
    let status = status?;
    failure?;
    Ok(status)
}
