//! Which pending updates fix a security problem.

use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

use super::PackageManager;

/// Names of packages with a security update. dnf's `repoquery` is used because `check-upgrade`
/// reports "found some" through its exit code, which loses the list on the way back.
pub struct PackageListSecurityBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: PackageManager,
}

impl<'a> PackageListSecurityBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, manager: PackageManager) -> Self {
        Self { executor, manager }
    }

    pub fn command(&self) -> (&'static str, &'static [&'static str]) {
        match self.manager {
            PackageManager::Apt => ("apt", &["list", "--upgradable"]),
            _ => (
                "dnf",
                &["-q", "repoquery", "--upgrades", "--security", "--qf", "%{name}\\n"],
            ),
        }
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        let (program, args) = self.command();
        self.executor.run(program, args).await
    }
}

impl IntoCommand for PackageListSecurityBuilder<'_> {
    fn build_str(&self) -> String {
        let (program, args) = self.command();
        std::iter::once(program.to_string())
            .chain(args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// apt names the suites offering a version, such as `jammy-updates,jammy-security`.
pub fn is_security_suite(suites: &str) -> bool {
    suites.split(',').any(|suite| suite.ends_with("-security"))
}

pub fn parse_security(manager: PackageManager, output: &str) -> Vec<String> {
    let mut names: Vec<String> = match manager {
        PackageManager::Apt => output
            .lines()
            .filter_map(|line| {
                let (name, rest) = line.split_once('/')?;
                let suites = rest.split_whitespace().next()?;
                is_security_suite(suites).then(|| name.to_string())
            })
            .collect(),
        _ => output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
    };
    names.sort();
    names.dedup();
    names
}
