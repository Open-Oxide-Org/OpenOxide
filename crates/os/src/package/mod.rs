use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;

pub mod available;
pub mod clean;
pub mod command;
pub mod install;
pub mod installed;
pub mod list;
pub mod matches;
pub mod name;
pub mod package_builder;
pub mod preview;
pub mod release;
pub mod remove;
pub mod search;
pub mod security;
pub mod update;
pub mod upgradable;
pub mod upgrade;

pub use available::PackageAvailableBuilder;
pub use clean::PackageCleanBuilder;
pub use command::{AptEnv, AptOption, PackageCommand};
pub use install::PackageInstallBuilder;
pub use installed::PackageCheckInstalledBuilder;
pub use list::{InstalledPackage, PackageListFieldsBuilder, PackageListInstalledBuilder, parse_installed};
pub use matches::{
    MAX_CANDIDATES, MAX_QUERY, MIN_QUERY, PackageCandidate, PackageMatchesBuilder, PackageQuery, parse_matches,
};
pub use name::PackageName;
pub use package_builder::PackageBuilder;
pub use preview::{PackagePreviewRemoveBuilder, RemovalPreview, parse_apt_removals};
pub use release::{detect_manager_strict, detect_search_manager, manager_for_release};
pub use remove::PackageRemoveBuilder;
pub use search::PackageSearchBuilder;
pub use security::{PackageListSecurityBuilder, is_security_suite, parse_security};
pub use update::{PackageRefreshBuilder, PackageUpdateIndexBuilder};
pub use upgradable::PackageListUpgradableBuilder;
pub use upgrade::{PackageUpgradeAllBuilder, PackageUpgradeBuilder, PackageUpgradeSecurityBuilder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Apt,
    Dnf,
    Yum,
    Apk,
    Pacman,
    Zypper,
    Xbps,
    Emerge,
    Nix,
    Brew,
}

pub async fn detect_manager(executor: &CommandExecutor) -> PackageManager {
    let os = crate::OsCli::new(executor);
    if os.has_command("apt-get").run().await.is_ok() {
        PackageManager::Apt
    } else if os.has_command("dnf").run().await.is_ok() {
        PackageManager::Dnf
    } else if os.has_command("yum").run().await.is_ok() {
        PackageManager::Yum
    } else if os.has_command("apk").run().await.is_ok() {
        PackageManager::Apk
    } else if os.has_command("pacman").run().await.is_ok() {
        PackageManager::Pacman
    } else if os.has_command("zypper").run().await.is_ok() {
        PackageManager::Zypper
    } else if os.has_command("xbps-install").run().await.is_ok() {
        PackageManager::Xbps
    } else if os.has_command("emerge").run().await.is_ok() {
        PackageManager::Emerge
    } else if os.has_command("nix-env").run().await.is_ok() {
        PackageManager::Nix
    } else if os.has_command("brew").run().await.is_ok() {
        PackageManager::Brew
    } else {
        PackageManager::Apt // Default fallback
    }
}

pub struct PackageCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> PackageCli<'a> {
    pub fn list_installed(&self) -> PackageListInstalledBuilder<'a> {
        PackageListInstalledBuilder::new(self.executor)
    }
    pub fn list_upgradable(&self) -> PackageListUpgradableBuilder<'a> {
        PackageListUpgradableBuilder::new(self.executor)
    }
    pub fn search(&self, query: impl IntoCommand) -> PackageSearchBuilder<'a> {
        PackageSearchBuilder::new(self.executor, query)
    }
    pub fn matches(&self, manager: PackageManager, query: PackageQuery) -> PackageMatchesBuilder<'a> {
        PackageMatchesBuilder::new(self.executor, manager, query)
    }
    pub fn update_index(&self) -> PackageUpdateIndexBuilder<'a> {
        PackageUpdateIndexBuilder::new(self.executor)
    }
    pub fn upgrade_all(&self) -> PackageUpgradeAllBuilder<'a> {
        PackageUpgradeAllBuilder::new(self.executor)
    }
    pub fn refresh_index(&self, manager: PackageManager) -> Option<PackageCommand> {
        PackageRefreshBuilder::command(manager)
    }
    pub fn upgrade(&self, names: Vec<PackageName>) -> PackageUpgradeBuilder {
        PackageUpgradeBuilder::new(names)
    }
    pub fn upgrade_security(&self, manager: PackageManager) -> Option<PackageCommand> {
        PackageUpgradeSecurityBuilder::command(manager)
    }
    pub fn list_security(&self, manager: PackageManager) -> PackageListSecurityBuilder<'a> {
        PackageListSecurityBuilder::new(self.executor, manager)
    }
    pub fn preview_remove(&self, manager: PackageManager, name: PackageName) -> PackagePreviewRemoveBuilder<'a> {
        PackagePreviewRemoveBuilder::new(self.executor, manager, name)
    }
    pub fn available(&self, manager: PackageManager, name: PackageName) -> PackageAvailableBuilder<'a> {
        PackageAvailableBuilder::new(self.executor, manager, name)
    }
    pub fn clean(&self) -> PackageCleanBuilder<'a> {
        PackageCleanBuilder::new(self.executor)
    }
    pub fn package(&self, name: impl IntoCommand) -> PackageBuilder<'a> {
        PackageBuilder::new(self.executor, name)
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod tests;
