use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::target::ResourceTarget;

/// The outgoing connector of a node an edge leaves from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Port {
    #[default]
    Next,
    True,
    False,
    Error,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConditionOperator {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NonEmpty,
    ExitCodeZero,
    Empty,
    StartsWith,
    EndsWith,
    /// Both sides read as numbers; anything else is false.
    GreaterThan,
    LessThan,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelayUnit {
    Seconds,
    #[default]
    Minutes,
    Hours,
}

impl DelayUnit {
    pub fn seconds(self) -> u64 {
        match self {
            Self::Seconds => 1,
            Self::Minutes => 60,
            Self::Hours => 3600,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

/// How many workflows may run inside one another.
pub const MAX_SUBWORKFLOW_DEPTH: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NestingError {
    #[error("Workflow {0} would run itself again through its sub-workflows.")]
    Cycle(u64),
    #[error("Sub-workflows may be nested at most {MAX_SUBWORKFLOW_DEPTH} deep.")]
    TooDeep,
}

/// Whether the workflow `next` may run as a sub-workflow of the chain of workflows already running,
/// outermost first.
pub fn check_nesting(running: &[u64], next: u64) -> Result<(), NestingError> {
    if running.contains(&next) {
        return Err(NestingError::Cycle(next));
    }
    if running.len() >= MAX_SUBWORKFLOW_DEPTH {
        return Err(NestingError::TooDeep);
    }

    Ok(())
}

/// The panel's request layer turns blank text into `null`, so a blank field arrives as no text at all.
fn blank_text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

fn default_timeout_secs() -> u64 {
    300
}

/// What a node does. Text fields may use `{{trigger.*}}` and `{{steps.<id>.*}}` templates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeConfig {
    Trigger,
    RunCommand {
        /// `None` means no server is chosen yet, and the step fails.
        server_id: Option<u64>,
        #[serde(default, deserialize_with = "blank_text")]
        command: String,
        #[serde(default = "default_timeout_secs")]
        timeout_secs: u64,
    },
    DeployService {
        service_id: u64,
    },
    HttpRequest {
        #[serde(default)]
        method: HttpMethod,
        #[serde(default, deserialize_with = "blank_text")]
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        body: Option<String>,
    },
    Condition {
        #[serde(default, deserialize_with = "blank_text")]
        left: String,
        #[serde(default)]
        operator: ConditionOperator,
        #[serde(default, deserialize_with = "blank_text")]
        right: String,
    },
    Delay {
        amount: u64,
        #[serde(default)]
        unit: DelayUnit,
    },
    Notify {
        channel_id: Option<u64>,
        #[serde(default, deserialize_with = "blank_text")]
        title: String,
        #[serde(default, deserialize_with = "blank_text")]
        message: String,
    },
    ServiceControl {
        service_id: u64,
        action: ServiceAction,
    },
    BackupService {
        service_id: u64,
    },
    SwarmScale {
        service_id: u64,
        replicas: u32,
    },
    /// Runs another workflow to the end and continues with its result.
    RunWorkflow {
        workflow_id: u64,
    },
    /// Does one thing to one stored resource: renew a certificate, sync a DNS zone, roll a service back.
    ResourceAction {
        target: ResourceTarget,
    },
}

/// The kind of a node without its settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Trigger,
    RunCommand,
    DeployService,
    HttpRequest,
    Condition,
    Delay,
    Notify,
    ServiceControl,
    BackupService,
    SwarmScale,
    RunWorkflow,
    ResourceAction,
}

impl NodeConfig {
    pub fn kind(&self) -> NodeKind {
        match self {
            Self::Trigger => NodeKind::Trigger,
            Self::RunCommand { .. } => NodeKind::RunCommand,
            Self::DeployService { .. } => NodeKind::DeployService,
            Self::HttpRequest { .. } => NodeKind::HttpRequest,
            Self::Condition { .. } => NodeKind::Condition,
            Self::Delay { .. } => NodeKind::Delay,
            Self::Notify { .. } => NodeKind::Notify,
            Self::ServiceControl { .. } => NodeKind::ServiceControl,
            Self::BackupService { .. } => NodeKind::BackupService,
            Self::SwarmScale { .. } => NodeKind::SwarmScale,
            Self::RunWorkflow { .. } => NodeKind::RunWorkflow,
            Self::ResourceAction { .. } => NodeKind::ResourceAction,
        }
    }

    /// The ports edges may leave this node from.
    pub fn ports(&self) -> &'static [Port] {
        match self.kind() {
            NodeKind::Trigger | NodeKind::Delay | NodeKind::Notify => &[Port::Next],
            NodeKind::RunCommand
            | NodeKind::DeployService
            | NodeKind::HttpRequest
            | NodeKind::ServiceControl
            | NodeKind::BackupService
            | NodeKind::SwarmScale
            | NodeKind::RunWorkflow
            | NodeKind::ResourceAction => &[Port::Next, Port::Error],
            NodeKind::Condition => &[Port::True, Port::False],
        }
    }
}
