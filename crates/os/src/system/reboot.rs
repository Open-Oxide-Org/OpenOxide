//! Delayed reboot, and how to tell that it happened or is wanted.

use crate::exec::{CommandExecutor, ExecError, ExecResult};
use crate::package::PackageManager;

const APT_MARKER: &str = "/var/run/reboot-required";

/// Whether an update waits for a reboot: apt leaves a marker file, dnf exits 1 from
/// `needs-restarting -r`. An error means the host could not say.
pub struct RebootRequiredBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: PackageManager,
}

impl<'a> RebootRequiredBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, manager: PackageManager) -> Self {
        Self { executor, manager }
    }

    pub fn command(&self) -> (&'static str, &'static [&'static str]) {
        match self.manager {
            PackageManager::Apt => ("test", &["-f", APT_MARKER]),
            _ => ("dnf", &["needs-restarting", "-r"]),
        }
    }

    pub async fn run(self) -> ExecResult<bool> {
        let (program, args) = self.command();
        let marker = self.manager == PackageManager::Apt;
        match self.executor.run(program, args).await {
            Ok(_) => Ok(marker),
            Err(ExecError::CommandFailed { code: Some(1), .. }) => Ok(!marker),
            Err(error) => Err(error),
        }
    }
}
