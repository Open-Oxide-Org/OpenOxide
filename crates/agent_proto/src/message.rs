//! Control messages. Unknown fields are ignored so a panel and host one version apart still talk.

use serde::{Deserialize, Serialize};

/// The first frame of every stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    pub protocol: u16,
    pub stream: StreamKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Control,
    GetServerMetrics,
    StreamServerMetrics,
    GetMetricsHistory,
    StreamContainerStats,
    GetContainerStates,
    WatchContainerStates,
    ExecTask,
    RunScript,
    AttachExec,
    CancelExec,
    Shell,
    UploadFile,
    DbStudio,
    DbInsights,
    ApplyUpdate,
    /// One a newer panel has and this build does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Exec,
    ReadProc,
    DiskUsage,
    Pty,
    EmitEvent,
    Log,
    MetricsHistory,
    DbMetrics,
    DetachedExec,
    ApplyUpdate,
    /// One a newer host has and this build does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostHello {
    pub protocol: u16,
    pub agent_version: String,
    /// Changes when the host process restarts.
    pub instance_id: String,
    pub arch: String,
    pub capabilities: Vec<Capability>,
}

/// Panel to host, on the control stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlRequest {
    Ping { seq: u64 },
}

/// Host to panel, on the control stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlReply {
    Hello(HostHello),
    Pong(Pong),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pong {
    pub seq: u64,
    /// Unix seconds on the host.
    pub timestamp: i64,
    pub instance_id: String,
}
