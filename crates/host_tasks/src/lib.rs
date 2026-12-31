//! Multi-step tasks written once: `openoxide-host` runs them on its own machine, and the panel
//! runs the same function over SSH when no agent can.
//!
//! A new task is a `#[task(..)]` function in its domain's `#[host_service]` block, plus its name in
//! the table below. Inside `handle`, [`ctx`] reaches the machine and [`emit`] reports; neither
//! follows into a spawned Tokio task. See the crate's README.
//!
//! What a domain file declares `pub` is exported from the crate root.

pub mod client;
mod runtime;
mod services;
mod tasks;
mod wire;

pub mod prelude;

use std::pin::Pin;

use os::exec::CommandExecutor;
pub use runtime::error::{DeployError, HostResult, is_transient};
pub use runtime::handler::Handler;
pub use runtime::{ctx, emit, retry};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use services::*;
pub use tasks::*;
use tokio::sync::mpsc::UnboundedSender;

/// What a running task says. `Done` or `Error` is always the last one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TaskEvent {
    Step {
        message: String,
    },
    Progress {
        completed: u32,
        total: u32,
    },
    Log {
        text: String,
    },
    /// How much of a container swap would have to be undone if the task stopped here.
    Rollout {
        stage: RolloutStage,
    },
    /// The same for a compose release.
    Compose {
        stage: ComposeStage,
    },
    /// About to be stopped for a transfer, so it has to be started again if the task never ends.
    Stopping {
        workload: StoppedWorkload,
    },
    Done {
        report: Value,
    },
    Error {
        message: String,
    },
}

pub type Events = UnboundedSender<TaskEvent>;

fn report(report: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(report).map_err(|error| error.to_string())
}

/// The enum every request travels as, and what runs each one.
macro_rules! host_tasks {
    ($($task:ident),* $(,)?) => {
        /// Every task, by the name it travels under.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "task", rename_all = "snake_case")]
        // Built once per dispatch, so a large request costs nothing worth boxing.
        #[allow(clippy::large_enum_variant)]
        pub enum HostTask {
            $($task($task),)*
        }

        impl HostTask {
            /// The request's type name.
            pub fn name(&self) -> &'static str {
                match self {
                    $(Self::$task(_) => stringify!($task),)*
                }
            }
        }

        $(
            impl From<$task> for HostTask {
                fn from(request: $task) -> Self {
                    Self::$task(request)
                }
            }
        )*

        /// Runs `task` on `executor`, ending the events with its report or its failure.
        pub async fn dispatch(task: HostTask, executor: &CommandExecutor, events: &Events) {
            // Boxed: inline, every task's state would be part of every caller's future, and a
            // caller's `Send` proof would have to walk through all of them.
            let work: Pin<Box<dyn Future<Output = Result<Value, String>> + Send>> = match task {
                $(HostTask::$task(request) => Box::pin(async move { report(request.handle().await?) }),)*
            };
            let result = ctx::scope(executor.clone(), events.clone(), work).await;
            // Nobody listening is not the task's concern: its work is already done.
            let _ = events.send(match result {
                Ok(report) => TaskEvent::Done { report },
                Err(message) => TaskEvent::Error { message },
            });
        }
    };
}

host_tasks! {
    // server
    CleanupServer,
    CollectDiagnostics,
    // packages
    PlanPackageChange,
    StartPackageUnit,
    // backups
    UploadDatabaseDump,
    DumpDatabase,
    TransferVolume,
    LoadDatabaseDump,
    PrepareVolumeTransfer,
    UploadVolume,
    DownloadVolume,
    PruneBackups,
    DiscardBackup,
    ListBackups,
    // firewall
    EditFirewall,
    ArmFirewall,
    ConfirmFirewall,
    ChangeFirewall,
    // fail2ban
    BanAddress,
    UnbanAddress,
    SetFail2banRunning,
    WhitelistAddresses,
    InspectFail2ban,
    InspectFail2banJail,
    GuardedBan,
    GuardedUnban,
    // wireguard
    ApplyWireguard,
    ConfirmWireguard,
    RevertWireguard,
    // deploy
    PrepareDirectories,
    SignInRegistry,
    BuildApplication,
    PullImage,
    PushImage,
    RolloutContainer,
    ConnectNetwork,
    ComposeUp,
    ComposeDown,
    RecreateCompose,
    PrepareCompose,
    RevertCompose,
    WriteComposeOverride,
    RemovePreviousStack,
    DeployStack,
    PreflightStack,
    BuildStackImages,
    PrepareBinds,
    EnsureOverlays,
    DeploySwarmService,
    PruneStackObjects,
    EnableSwarmStatements,
    WriteProxyRoute,
    ReplaceProxyContainer,
    StageProxyFiles,
    DeployProxyService,
    DeployApplication,
    PublishRoutes,
    DeployCompose,
    RemoveService,
    ReleaseSwarmService,
    ServiceLifecycle,
}
