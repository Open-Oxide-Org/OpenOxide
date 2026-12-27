//! What a failed Docker command means. The CLI only reports stderr and the Engine API a status with
//! a message, so every match on the wording of either lives here.

use crate::exec::ExecError;

pub use crate::exec::{
    ExecError as DockerError, ExecExitStatus as DockerExitStatus, ExecOutput as DockerOutput,
    ExecResult as DockerResult, ExecStreamEvent as DockerStreamEvent,
};

/// Whether a retry can help. A missing object is not transient.
pub fn is_transient_docker_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "cannot connect to the docker daemon",
        "docker daemon",
        "connection refused",
        "connection reset",
        "service unavailable",
        "temporarily unavailable",
        "context deadline exceeded",
        "command output parsing failed",
        "expected a sequence",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

/// The Docker Swarm errors people hit most, told apart by the daemon's wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockerErrorKind {
    BehindNat,
    PeerUnreachable,
    /// Docker refused a change that would have cost the cluster its quorum; it still has it.
    QuorumAtRisk,
    QuorumLost,
    AlreadyInSwarm,
    LostNode,
    NodeNotDown,
    SwarmLocked,
    CertificatesExpired,
    Other,
}

const QUORUM_AT_RISK: &[&str] = &["loss of quorum", "without a raft quorum"];
const QUORUM_LOST: &[&str] = &[
    "does not have a leader",
    "no elected cluster leader",
    "no leader",
    "quorum",
    "code = deadline",
];

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

impl DockerErrorKind {
    /// The first kind that matches wins, so the order is significant.
    pub fn classify(stderr: &str) -> Self {
        let lower = stderr.to_lowercase();
        let known: [(Self, &[&str]); 9] = [
            (
                Self::BehindNat,
                &[
                    "prospective new cluster member",
                    "advertised address",
                    "can't initialize raft node",
                ],
            ),
            (
                Self::PeerUnreachable,
                &["connection refused", "no route to host", "i/o timeout"],
            ),
            (Self::QuorumAtRisk, QUORUM_AT_RISK),
            (Self::QuorumLost, QUORUM_LOST),
            (
                Self::AlreadyInSwarm,
                &["already part of a swarm", "this node is already"],
            ),
            (Self::LostNode, &["raft memberlist"]),
            (Self::NodeNotDown, &["not down", "must be down"]),
            (Self::SwarmLocked, &["needs to be unlocked"]),
            (Self::CertificatesExpired, &["swarm certificates have expired"]),
        ];
        known
            .iter()
            .find(|(_, needles)| contains_any(&lower, needles))
            .map_or(Self::Other, |(kind, _)| *kind)
    }
}

/// Whether a failed `node ls` or a manager's status says the cluster has no leader, rather than that
/// the host failed.
pub fn is_quorum_loss(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    !contains_any(&lower, QUORUM_AT_RISK) && contains_any(&lower, QUORUM_LOST)
}

/// Whether a failed read says this manager can no longer be asked, so another one might answer. An
/// agent that refused the command reads as unreachable here; callers that care rule that out first.
pub fn manager_unreachable(error: &ExecError) -> bool {
    match error {
        ExecError::Agent(_)
        | ExecError::Ssh(_)
        | ExecError::ChannelOpen(_)
        | ExecError::Io(_)
        | ExecError::IoCommand { .. }
        | ExecError::Timeout { .. } => true,
        ExecError::CommandFailed { stderr: message, .. } | ExecError::DockerApi { message, .. } => {
            let lower = message.to_lowercase();
            contains_any(
                &lower,
                &[
                    "cannot connect to the docker daemon",
                    "not a swarm manager",
                    "code = unavailable",
                ],
            ) || is_quorum_loss(&lower)
        }
        _ => false,
    }
}

/// The kinds of object Docker reports as missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub enum DockerObject {
    Service,
    Node,
    Network,
    Secret,
    Config,
    Task,
}

/// Whether Docker's wording says the `kind` called `name` does not exist. The CLI says
/// `no such service: web`, the daemon `service web not found`.
pub fn message_is_missing(message: &str, kind: DockerObject, name: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains(&format!("no such {kind}")) || lower.contains(&format!("{kind} {} not found", name.to_lowercase()))
}

/// [`message_is_missing`] for a failed command; an Engine API failure also has to be a 404.
pub fn is_missing(error: &ExecError, kind: DockerObject, name: &str) -> bool {
    match error {
        ExecError::CommandFailed { stderr, .. } => message_is_missing(stderr, kind, name),
        ExecError::DockerApi { status, message } => *status == 404 && message_is_missing(message, kind, name),
        _ => false,
    }
}

/// Whether creating an object failed only because one of that name is already there.
pub fn is_already_exists(error: &ExecError) -> bool {
    let (ExecError::CommandFailed { stderr: message, .. } | ExecError::DockerApi { message, .. }) = error else {
        return false;
    };
    contains_any(
        &message.to_lowercase(),
        &[
            "already exists",
            "code = alreadyexists",
            "name conflicts with an existing object",
        ],
    )
}
