//! What the direct listener must have before it may accept connections.

use std::time::Duration;
use tokio_stream::{Stream, StreamExt};

use std::net::SocketAddr;

#[derive(Debug, thiserror::Error)]
#[error("refusing to listen on {0} without authentication: set OPENOXIDE_TOKEN or require client certificates (mTLS)")]
pub struct Unauthenticated(SocketAddr);

/// Only this machine can reach a loopback address; anything else needs a token or client certificates.
pub fn require_auth(addr: SocketAddr, has_token: bool, client_certs_required: bool) -> Result<(), Unauthenticated> {
    if addr.ip().is_loopback() || has_token || client_certs_required {
        Ok(())
    } else {
        Err(Unauthenticated(addr))
    }
}

/// How long to leave a failing `accept` alone.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// Slows down after a failed accept: out of descriptors it fails again at once, and tonic's loop
/// would spin on it for as long as that lasts.
pub fn paced<S, T>(incoming: S) -> impl Stream<Item = std::io::Result<T>>
where
    S: Stream<Item = std::io::Result<T>>,
{
    incoming.then(|accepted| async {
        if accepted.is_err() {
            tokio::time::sleep(ACCEPT_PAUSE).await;
        }
        accepted
    })
}
