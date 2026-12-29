//! Package changes: planned against what the host says right now, then started in a systemd unit of
//! their own, which neither the panel nor the agent can stop half way. Following it is the panel's.

use crate::services::packages::{package_command, package_support};
use agent_proto_macros::host_service;
use os::package::PackageCommand;

use crate::prelude::*;

#[host_service]
impl Packages {
    /// The host refuses a removal that touches a protected package.
    #[task(PlanPackageChange)]
    async fn plan_change(
        change: PackageChange,
        packages: Vec<String>,
        /// Names the packages among `packages`, or among what a removal would take, that must stay.
        protected: Vec<ProtectedMatch>,
    ) -> Result<Option<PackageLaunch>, String> {
        let executor = ctx::executor();
        let manager = package_support(&executor).await?;
        let protection = |name: &str| {
            protected
                .iter()
                .find(|rule| rule.matches(name))
                .map(|rule| format!("{name} is protected: it is part of {}.", rule.group))
        };
        let command = package_command(&executor, manager, change, &packages, &protection).await?;
        Ok(command.map(PackageLaunch::from))
    }

    /// Starts `launch` in the transient unit `unit`, its output appended to `log_dir`. No `stdbuf`: its
    /// `LD_PRELOAD` leaks into dpkg's hooks and breaks them.
    #[task(StartPackageUnit)]
    async fn start_unit(unit: String, log_dir: String, launch: PackageLaunch) -> Result<(), String> {
        crate::services::packages::start_unit(unit, log_dir, launch).await
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageLaunch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl From<PackageCommand> for PackageLaunch {
    fn from(command: PackageCommand) -> Self {
        Self {
            program: command.program().to_string(),
            args: command.args().to_vec(),
            env: command
                .env()
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageChange {
    Refresh,
    UpgradeAll,
    UpgradeSecurity,
    UpgradeSelected,
    Install,
    Remove,
}

/// One entry of the panel's protected list, sent with the change it guards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedMatch {
    pub pattern: NamePattern,
    /// What the package belongs to, as the refusal says it.
    pub group: String,
}

impl ProtectedMatch {
    pub(crate) fn matches(&self, name: &str) -> bool {
        // An architecture suffix (`libc6:amd64`) names the same package.
        let name = name.split_once(':').map_or(name, |(base, _)| base).to_ascii_lowercase();
        match &self.pattern {
            NamePattern::Exact(text) => name == *text,
            NamePattern::Prefix(text) => name.starts_with(text.as_str()),
            NamePattern::Suffix(text) => name.ends_with(text.as_str()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub enum NamePattern {
    Exact(String),
    Prefix(String),
    Suffix(String),
}

/// Why a package may not be removed, as the caller's protected list has it.
pub type Protection<'a> = &'a (dyn Fn(&str) -> Option<String> + Sync);

/// A removal the panel already looked over, and everything it agreed may go.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalCheck {
    pub removes: Vec<String>,
    /// Why it is refused; absent when it may go ahead.
    pub refusal: Option<String>,
}
