use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

/// The port managers accept joins and Raft traffic on.
pub const MANAGER_PORT: u16 = 2377;
/// Swarm's gossip port; every node listens on it, so a joined node can be probed before it is made a manager.
pub const GOSSIP_PORT: u16 = 7946;
/// The overlay network's VXLAN data path.
pub const OVERLAY_PORT: u16 = 4789;

/// The address other nodes should reach a host on: a literal IP in `host`, else its public IP.
/// `None` lets Docker pick, which only fails on hosts with several addresses.
pub fn advertise_addr(host: &str, public_ip: Option<&str>) -> Option<String> {
    let usable = |value: &str| {
        value
            .trim()
            .parse::<IpAddr>()
            .ok()
            .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
            .map(|ip| ip.to_string())
    };
    usable(host).or_else(|| public_ip.and_then(usable))
}

/// The `host:port` a node joins through.
pub fn join_target(host: &str) -> String {
    // `node_addr` is a bare address; IPv6 needs brackets before the port.
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{MANAGER_PORT}")
    } else {
        format!("{host}:{MANAGER_PORT}")
    }
}

/// A node's state as the swarm manager reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, strum::EnumString, strum::Display)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum NodeState {
    Ready,
    Down,
    Disconnected,
    #[default]
    Unknown,
}

/// This host's membership, as `docker info` reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, strum::EnumString, strum::Display)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum LocalNodeState {
    #[default]
    Inactive,
    Pending,
    Active,
    Error,
    Locked,
}

/// Whether a manager's Raft member answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, strum::EnumString, strum::Display)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum Reachability {
    #[default]
    Unknown,
    Unreachable,
    Reachable,
}

/// The `UpdateStatus.State` of a service.
#[derive(Debug, Clone, PartialEq, Eq, strum::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum UpdateState {
    Completed,
    Updating,
    RollbackStarted,
    Paused,
    RollbackPaused,
    RollbackCompleted,
    /// A state newer than this client.
    #[strum(default)]
    Other(String),
}

impl UpdateState {
    pub fn parse(state: &str) -> Self {
        state.parse().unwrap_or_else(|_| Self::Other(state.to_owned()))
    }

    pub fn is_success(&self) -> bool {
        *self == Self::Completed
    }

    pub fn is_in_progress(&self) -> bool {
        matches!(self, Self::Updating | Self::RollbackStarted)
    }

    pub fn is_failure(&self) -> bool {
        matches!(self, Self::Paused | Self::RollbackPaused | Self::RollbackCompleted)
    }

    pub fn is_rollback(&self) -> bool {
        matches!(
            self,
            Self::RollbackStarted | Self::RollbackPaused | Self::RollbackCompleted
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveImage {
    Always,
    Changed,
    Never,
}

impl fmt::Display for ResolveImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveImage::Always => write!(f, "always"),
            ResolveImage::Changed => write!(f, "changed"),
            ResolveImage::Never => write!(f, "never"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeAvailability {
    Active,
    Pause,
    Drain,
}

impl fmt::Display for NodeAvailability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeAvailability::Active => write!(f, "active"),
            NodeAvailability::Pause => write!(f, "pause"),
            NodeAvailability::Drain => write!(f, "drain"),
        }
    }
}

impl FromStr for NodeAvailability {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "active" => Ok(NodeAvailability::Active),
            "pause" => Ok(NodeAvailability::Pause),
            "drain" => Ok(NodeAvailability::Drain),
            _ => Err(format!("Invalid node availability: {}", s)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum NodeRole {
    #[default]
    Worker,
    Manager,
}

impl fmt::Display for NodeRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NodeRole::Worker => write!(f, "worker"),
            NodeRole::Manager => write!(f, "manager"),
        }
    }
}

impl FromStr for NodeRole {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "worker" => Ok(NodeRole::Worker),
            "manager" => Ok(NodeRole::Manager),
            _ => Err(format!("Invalid node role: {}", s)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwarmRole {
    Worker,
    Manager,
}

impl fmt::Display for SwarmRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SwarmRole::Worker => write!(f, "worker"),
            SwarmRole::Manager => write!(f, "manager"),
        }
    }
}

impl FromStr for SwarmRole {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "worker" => Ok(SwarmRole::Worker),
            "manager" => Ok(SwarmRole::Manager),
            _ => Err(format!("Invalid swarm role: {}", s)),
        }
    }
}
