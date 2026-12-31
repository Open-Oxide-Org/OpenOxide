pub use advertise_addr::{detect_advertise_addr, detect_advertise_addr_cancelled};
pub use agent::{AgentCommandRequest, AgentExecutor, AgentTransport};
pub use arg_builder::ArgBuilder;
pub use error::{ExecError, ExecResult};
pub use exec_local::LocalExecutor;
pub use exec_remote::{CommandEnd, CommandFinished, CommandObserver, RemoteExecutor, RemoteTerminal};
pub use script::{Condition, IfBuilder, IfThenBuilder, IntoCommand, ScriptPipeline};
pub use types::{
    CommandExecutor, ExecBytesOutput, ExecExitStatus, ExecOutput, ExecStreamEvent, ExecutionKind, MAX_CAPTURED_BYTES,
    SshAuth, SshHostKey, capture,
};

pub mod pipeline {
    pub use super::script::{Condition, IfBuilder, IfThenBuilder, IntoCommand, ScriptPipeline};
}

pub mod advertise_addr;
pub mod agent;
pub mod arg_builder;
pub mod error;
pub mod exec_local;
pub mod exec_remote;
pub mod live;
pub mod script;
pub mod types;
