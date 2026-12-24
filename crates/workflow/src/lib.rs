//! Typed workflow graphs and the runner that walks them.
//!
//! The crate knows nothing about databases, HTTP or SSH: a host application implements
//! [`NodeExecutor`] to run the nodes that touch the outside world.

mod catalog;
mod export;
mod graph;
mod node;
mod resources;
mod runner;
mod status;
mod target;
mod template;
mod trigger;

pub use catalog::{TemplateError, TemplateId, TemplateInfo};
pub use export::{EXPORT_SCHEMA_VERSION, ExportError, WorkflowExport};
pub use graph::{Edge, GraphError, Node, Position, WorkflowGraph};
pub use node::{
    ConditionOperator, DelayUnit, HttpMethod, MAX_SUBWORKFLOW_DEPTH, NestingError, NodeConfig, NodeKind, Port,
    ServiceAction, check_nesting,
};
pub use resources::Resources;
pub use runner::{
    Checkpoint, NodeExecutor, Outcome, RunReport, StepRecord, StepResult, StepUpdate, Waiting, render_config, run,
    run_from,
};
pub use status::{RunStatus, StepStatus};
pub use target::{CertificateAction, DnsZoneAction, PanelBackupAction, ResourceTarget, ServiceTask};
pub use template::{Context, render, render_shell};
pub use trigger::{DeployOutcome, EventScope, EventSubject, WorkflowEvent, WorkflowTrigger};
