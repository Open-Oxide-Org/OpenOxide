//! What removing a package would do, without doing it.

use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecError, ExecResult};

use super::{PackageManager, PackageName};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemovalPreview {
    /// Every package the removal would take, the named one included.
    Removes(Vec<String>),
    /// Other installed packages need it, so it cannot go alone. The manager's own explanation.
    NeededBy(String),
}

pub struct PackagePreviewRemoveBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: PackageManager,
    name: PackageName,
}

impl<'a> PackagePreviewRemoveBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, manager: PackageManager, name: PackageName) -> Self {
        Self {
            executor,
            manager,
            name,
        }
    }

    /// apt simulates the removal; rpm tests an erase of this package alone.
    pub fn command(&self) -> (&'static str, [&str; 3]) {
        match self.manager {
            PackageManager::Apt => ("apt-get", ["-s", "remove", self.name.as_str()]),
            _ => ("rpm", ["-e", "--test", self.name.as_str()]),
        }
    }

    pub async fn run(self) -> ExecResult<RemovalPreview> {
        let (program, args) = self.command();
        match self.executor.run(program, args).await {
            Ok(output) => Ok(RemovalPreview::Removes(match self.manager {
                PackageManager::Apt => parse_apt_removals(&output.stdout),
                _ => vec![self.name.as_str().to_string()],
            })),
            Err(ExecError::CommandFailed { stderr, .. })
                if self.manager != PackageManager::Apt && stderr.contains("Failed dependencies") =>
            {
                Ok(RemovalPreview::NeededBy(stderr.trim().to_string()))
            }
            Err(error) => Err(error),
        }
    }
}

impl IntoCommand for PackagePreviewRemoveBuilder<'_> {
    fn build_str(&self) -> String {
        let (program, args) = self.command();
        std::iter::once(program.to_string())
            .chain(args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// The `Remv name [version]` lines of `apt-get -s`; a purge would print `Purg`.
pub fn parse_apt_removals(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("Remv ").or_else(|| line.strip_prefix("Purg "))?;
            rest.split_whitespace().next().map(str::to_string)
        })
        .collect()
}
