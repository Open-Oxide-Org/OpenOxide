//! What a user is told about a failed Docker Swarm command; `os::docker::error` reads the wording.

use os::exec::ExecError;

pub use os::docker::error::{DockerErrorKind, is_quorum_loss};

const BEHIND_NAT_MESSAGE: &str = "The other managers cannot dial this server back (it is behind NAT or a firewall), which a manager needs. Make it a worker, or forward 2377/tcp, 7946/tcp+udp and 4789/udp to it.";

/// What the daemon's "can't find manager in raft memberlist" reads as.
pub(crate) const LOST_NODE_MESSAGE: &str =
    "The cluster has lost track of this node. Bring its server online so it can be re-attached, then try again.";

/// Actionable wording for a recognised error.
fn kind_message(kind: DockerErrorKind) -> Option<&'static str> {
    use DockerErrorKind as Kind;

    match kind {
        Kind::BehindNat => Some(BEHIND_NAT_MESSAGE),
        Kind::PeerUnreachable => Some(
            "Could not reach the other server. Check that it is online and that ports 2377/tcp, 7946/tcp+udp and 4789/udp are open between the nodes.",
        ),
        Kind::QuorumAtRisk => Some(
            "Docker refused, because removing this manager would cost the cluster its quorum. Add or bring back another manager first, then try again.",
        ),
        Kind::QuorumLost => Some(
            "The cluster has lost quorum, so it cannot change. Bring the other managers back online, or leave the Swarm on the remaining node and start a new one.",
        ),
        Kind::AlreadyInSwarm => Some("This server is already part of a Swarm. Leave it first, then try again."),
        Kind::LostNode => Some(LOST_NODE_MESSAGE),
        Kind::NodeNotDown => {
            Some("That node is still connected. Wait for it to go offline, or have it leave the Swarm first.")
        }
        Kind::SwarmLocked => Some("This manager is locked. Unlock it with the cluster's unlock key, then try again."),
        Kind::CertificatesExpired => {
            Some("This server's Swarm certificates have expired. Leave the Swarm and join it again.")
        }
        Kind::Other => None,
    }
}

/// A failed Swarm command, displayed as the message a user is shown.
#[derive(Debug, thiserror::Error)]
pub enum SwarmError {
    #[error("{}", super::update_agent_message(server))]
    AgentTooOld { server: String },
    #[error("{message}")]
    Docker { kind: DockerErrorKind, message: String },
}

impl SwarmError {
    /// Like `From`, but names the server whose agent refused the command as too old.
    pub fn for_server(error: &ExecError, server: &str) -> Self {
        if agent_refused(error) {
            Self::AgentTooOld {
                server: server.to_string(),
            }
        } else {
            error.into()
        }
    }
}

impl From<&ExecError> for SwarmError {
    fn from(error: &ExecError) -> Self {
        let raw = match error {
            ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
            other => other.to_string(),
        };
        Self::Docker {
            kind: DockerErrorKind::classify(&raw),
            message: friendly_error(&raw),
        }
    }
}

/// Plain-English, actionable wording for the Docker Swarm errors people hit most; anything else
/// passes through unchanged.
pub fn friendly_error(stderr: &str) -> String {
    kind_message(DockerErrorKind::classify(stderr)).map_or_else(|| stderr.to_string(), str::to_string)
}

/// Whether the host agent's policy refused the command, meaning the agent is older than the panel.
/// The agent reports that as an agent error, the mailbox as a failed command.
pub fn agent_refused(error: &ExecError) -> bool {
    let message = match error {
        ExecError::Agent(message) => message,
        ExecError::CommandFailed { stderr, .. } => stderr,
        _ => return false,
    }
    .trim();
    message.ends_with("is not allow-listed") || (message.contains(" flag `") && message.ends_with("is not allowed"))
}

/// Whether a failed read says this manager can no longer be asked, so another one might answer.
pub fn manager_unreachable(error: &ExecError) -> bool {
    !agent_refused(error) && os::docker::error::manager_unreachable(error)
}
