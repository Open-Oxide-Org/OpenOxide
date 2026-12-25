use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecResult};

use super::{PackageManager, PackageName};

/// Whether the index offers a package of exactly this name; apt would otherwise read an unknown
/// name holding `.` as a pattern.
pub struct PackageAvailableBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: PackageManager,
    name: PackageName,
}

impl<'a> PackageAvailableBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, manager: PackageManager, name: PackageName) -> Self {
        Self {
            executor,
            manager,
            name,
        }
    }

    pub fn command(&self) -> (&'static str, Vec<&str>) {
        match self.manager {
            PackageManager::Apt => ("apt-cache", vec!["show", "--no-all-versions", self.name.as_str()]),
            _ => ("dnf", vec!["-q", "repoquery", "--qf", "%{name}\\n", self.name.base()]),
        }
    }

    /// An error means the manager could not say, which includes apt's "no such package".
    pub async fn run(self) -> ExecResult<bool> {
        let (program, args) = self.command();
        let output = self.executor.run(program, args).await?;
        let name = self.name.base();
        Ok(output.stdout.lines().any(|line| match self.manager {
            PackageManager::Apt => line.strip_prefix("Package: ") == Some(name),
            _ => line.trim() == name,
        }))
    }
}

impl IntoCommand for PackageAvailableBuilder<'_> {
    fn build_str(&self) -> String {
        let (program, args) = self.command();
        std::iter::once(program.to_string())
            .chain(args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
