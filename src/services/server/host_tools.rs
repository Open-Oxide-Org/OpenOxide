//! Installs the [`HostTool`]s a managed host lacks, for hosts that were set up when a toolbox
//! container supplied them.

use std::time::Duration;

use os::exec::CommandExecutor;
use platform::utils::setup::HostTool;

use crate::actions::server_leases;
use crate::models::Server;
use crate::services::server::executor::ServerExecutor;

const PER_TOOL: Duration = Duration::from_secs(120);

/// Installs each missing tool on its own, so one failure costs only that tool. Returns the tools
/// that are still missing.
pub async fn install_missing(executor: &CommandExecutor) -> Vec<&'static str> {
    let mut failed = Vec::new();
    for tool in HostTool::REQUIRED.into_iter().chain(HostTool::OPTIONAL) {
        let installed = tokio::time::timeout(PER_TOOL, tool.ensure(executor)).await;
        if !matches!(installed, Ok(Ok(()))) {
            failed.push(tool.program());
        }
    }
    failed
}

/// What to tell the operator about `server`, or `None` when it has every tool. Never fails the
/// caller's work: a server that cannot be reached is a warning too.
pub async fn ensure(server_id: u64) -> laravel::Result<Option<String>> {
    let Some(server) = Server::find(server_id).await? else {
        return Ok(None);
    };
    let executor = match ServerExecutor::new(&server) {
        Ok(executor) => executor.script_executor().await,
        Err(error) => Err(error),
    };
    let warning = match executor {
        Ok(executor) => missing_warning(&install_missing(&executor).await),
        Err(error) => Some(format!("Host tools were not checked: {error}")),
    };
    if let Some(warning) = &warning {
        tracing::warn!(server_id, %warning, "Host tools are incomplete");
    }
    Ok(warning)
}

/// [`ensure`] under the server's lease, for callers that only report.
pub async fn warning(server_id: u64) -> Option<String> {
    let held = server_leases::holding(server_id, 1530, ensure(server_id)).await;
    match held {
        Ok(Some(Ok(warning))) => warning,
        Ok(Some(Err(error))) | Err(error) => Some(format!("Host tools were not checked: {error}")),
        Ok(None) => Some("Host tools were not checked: another operation was running on the host.".into()),
    }
}

pub fn missing_warning(missing: &[&str]) -> Option<String> {
    (!missing.is_empty()).then(|| {
        format!(
            "Could not install {} on this server; install it by hand or run Setup Server.",
            missing.join(", ")
        )
    })
}
