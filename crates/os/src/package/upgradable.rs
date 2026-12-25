use super::{PackageManager, detect_manager};
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

/// Lists the packages that have a newer version available, without changing anything.
pub struct PackageListUpgradableBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: Option<PackageManager>,
}

impl PackageManager {
    /// The read-only query that prints pending updates for this manager.
    pub const fn upgradable_command(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Apt => ("apt", &["list", "--upgradable"]),
            Self::Dnf => ("dnf", &["-q", "list", "--upgrades"]),
            Self::Yum => ("yum", &["-q", "list", "updates"]),
            Self::Apk => ("apk", &["version", "-l", "<"]),
            Self::Pacman => ("pacman", &["-Qu"]),
            Self::Zypper => ("zypper", &["--quiet", "list-updates"]),
            Self::Xbps => ("xbps-install", &["-un"]),
            Self::Emerge => ("emerge", &["--pretend", "--update", "--deep", "--newuse", "@world"]),
            Self::Nix => ("nix-env", &["-u", "--dry-run"]),
            Self::Brew => ("brew", &["outdated"]),
        }
    }
}

impl<'a> PackageListUpgradableBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor) -> Self {
        Self {
            executor,
            manager: None,
        }
    }
    pub fn manager(mut self, mgr: PackageManager) -> Self {
        self.manager = Some(mgr);
        self
    }
    pub async fn run(self) -> ExecResult<ExecOutput> {
        let manager = match self.manager {
            Some(manager) => manager,
            None => detect_manager(self.executor).await,
        };
        let (program, args) = manager.upgradable_command();
        self.executor.run(program, args).await
    }
}

impl IntoCommand for PackageListUpgradableBuilder<'_> {
    fn build_str(&self) -> String {
        let (program, args) = self.manager.unwrap_or(PackageManager::Apt).upgradable_command();
        std::iter::once(program)
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
    }
}
