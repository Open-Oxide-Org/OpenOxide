//! What a `host_op` log line says, on both ends of a link. A line never carries arguments, scripts,
//! input or error text, which can hold secrets.

use serde::Serialize;

/// The log target of every line, so one filter controls them: `LOG_LEVEL=info,host_op=debug`.
pub const TARGET: &str = "host_op";

/// How an operation reached its server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    AgentTask,
    AgentRpc,
    SshFallback,
    Mailbox,
}

impl Transport {
    pub const ALL: [Self; 4] = [Self::AgentTask, Self::AgentRpc, Self::SshFallback, Self::Mailbox];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AgentTask => "agent_task",
            Self::AgentRpc => "agent_rpc",
            Self::SshFallback => "ssh_fallback",
            Self::Mailbox => "mailbox",
        }
    }
}

/// How an operation ended. A command that exits non-zero is `Ok`: the transport carried it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    Err,
    Cancelled,
    Unsupported,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Err => "err",
            Self::Cancelled => "cancelled",
            Self::Unsupported => "unsupported",
        }
    }
}

/// The part of a command id that both ends log: at most eight characters. A mailbox command reaches
/// the host as `{row id}:{queued at}`, and the panel knows it by the row id alone.
pub fn short_id(command_id: &str) -> &str {
    let id = command_id.split_once(':').map_or(command_id, |(row, _)| row);
    id.get(..8).unwrap_or(id)
}

/// The first word of a program, the only part of a command that is logged. `None` for a word that
/// assigns a variable, whose value may be a secret.
pub fn program_name(program: &str) -> Option<&str> {
    program.split_whitespace().next().filter(|word| !word.contains('='))
}
