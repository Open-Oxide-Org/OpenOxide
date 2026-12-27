//! What a package operation may do on a host, decided against what the host says right now.

use os::OsCli;
use os::exec::CommandExecutor;
use os::package::{
    InstalledPackage, PackageCommand, PackageManager, PackageName, PackageUpgradeSecurityBuilder, RemovalPreview,
    detect_manager_strict, parse_installed, parse_security,
};
use serde::{Deserialize, Serialize};

use crate::models::{PackageOperation, Server};
use crate::services::server;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::{Inspected, failure};

const MAX_LISTED: usize = 300;
pub const MAX_SELECTED: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Removal {
    pub name: String,
    /// Everything that would go, the named package included.
    pub removes: Vec<String>,
    /// Why it is refused; absent when it may go ahead.
    pub refusal: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub protected: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct InstalledList {
    pub packages: Vec<Installed>,
    /// How many matched, which can be more than were sent.
    pub total: usize,
}

pub async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

/// The manager this host's packages may be changed with, or why they may not be.
pub async fn support(executor: &CommandExecutor) -> Result<PackageManager, String> {
    let os = OsCli::new(executor);
    let (ostree, manager, systemd) = tokio::join!(
        os.file("/run/ostree-booted").exists().run(),
        detect_manager_strict(executor),
        os.dir("/run/systemd/system").exists().run(),
    );
    if ostree.is_ok() {
        return Err("This is an image-based system; change its packages on the host.".into());
    }
    let manager = manager.ok_or("The panel changes packages only on apt and dnf distributions.")?;
    if systemd.is_err() {
        return Err("This host does not run systemd, which package changes need.".into());
    }
    Ok(manager)
}

async fn installed_packages(
    executor: &CommandExecutor,
    manager: PackageManager,
) -> Result<Vec<InstalledPackage>, String> {
    let output = OsCli::new(executor)
        .package_api()
        .list_installed()
        .manager(manager)
        .fields()
        .run()
        .await
        .map_err(|error| failure(&error))?;
    Ok(parse_installed(manager, &output.stdout))
}

/// Every package on the host; [`search`] narrows it.
pub async fn installed(server: &Server) -> Inspected<Vec<Installed>> {
    let listed = async {
        let executor = executor(server).await?;
        let manager = support(&executor).await?;
        installed_packages(&executor, manager).await
    };
    let mut packages = match listed.await {
        Ok(packages) => packages,
        Err(reason) => return Inspected::Unavailable { reason },
    };
    packages.sort_by(|a, b| (&a.name, &a.arch).cmp(&(&b.name, &b.arch)));
    let report = packages
        .into_iter()
        .map(|package| Installed {
            protected: server::protected_packages::protection(&package.name).is_some(),
            name: package.name,
            version: package.version,
            arch: package.arch,
        })
        .collect();
    Inspected::Ready { report }
}

pub fn search(mut packages: Vec<Installed>, query: &str) -> InstalledList {
    let query = query.trim().to_ascii_lowercase();
    packages.retain(|package| package.name.to_ascii_lowercase().contains(&query));
    let total = packages.len();
    packages.truncate(MAX_LISTED);
    InstalledList { packages, total }
}

fn is_installed(packages: &[InstalledPackage], name: &PackageName) -> bool {
    let arch = name.as_str().split_once(':').map(|(_, arch)| arch);
    packages
        .iter()
        .any(|package| package.name == name.base() && arch.is_none_or(|arch| package.arch == arch))
}

fn protected_refusal(name: &str) -> Option<String> {
    server::protected_packages::protection(name)
        .map(|group| format!("{name} is protected: it is part of {}.", group.label()))
}

/// Looks at what removing `name` would take, and refuses if any of it is protected.
pub async fn preview_removal(
    executor: &CommandExecutor,
    manager: PackageManager,
    name: &PackageName,
) -> Result<Removal, String> {
    let mut removal = Removal {
        name: name.as_str().to_string(),
        removes: Vec::new(),
        refusal: protected_refusal(name.as_str()),
    };
    if removal.refusal.is_some() {
        return Ok(removal);
    }
    if !is_installed(&installed_packages(executor, manager).await?, name) {
        removal.refusal = Some(format!("{} is not installed.", name.as_str()));
        return Ok(removal);
    }
    let preview = OsCli::new(executor)
        .package_api()
        .preview_remove(manager, name.clone())
        .run()
        .await
        .map_err(|error| failure(&error))?;
    match preview {
        RemovalPreview::Removes(names) => {
            removal.refusal = match names.is_empty() {
                true => Some("The package manager did not say what it would remove.".into()),
                false => names.iter().find_map(|name| protected_refusal(name)),
            };
            removal.removes = names;
        }
        RemovalPreview::NeededBy(explanation) => {
            removal.refusal = Some(format!("Other installed packages need it:\n{explanation}"));
        }
    }
    Ok(removal)
}

/// The command for a run, checked against the host as it is now. `None` when nothing needs doing.
pub async fn command(
    executor: &CommandExecutor,
    manager: PackageManager,
    operation: PackageOperation,
    names: &[String],
) -> Result<Option<PackageCommand>, String> {
    let names: Vec<PackageName> = names
        .iter()
        .map(|name| PackageName::parse(name).ok_or_else(|| format!("{name:?} is not a package name.")))
        .collect::<Result<_, _>>()?;
    let os = OsCli::new(executor);
    let packages = os.package_api();
    let single = || names.first().ok_or_else(|| "No package was named.".to_string());
    let unsupported = || "This package manager cannot do that.".to_string();

    match operation {
        PackageOperation::Refresh => packages.refresh_index(manager).map(Some).ok_or_else(unsupported),
        PackageOperation::UpgradeAll => packages
            .upgrade_all()
            .manager(manager)
            .command()
            .map(Some)
            .ok_or_else(unsupported),
        PackageOperation::UpgradeSecurity if manager == PackageManager::Dnf => {
            Ok(PackageUpgradeSecurityBuilder::command(manager))
        }
        PackageOperation::UpgradeSecurity => {
            let output = packages
                .list_security(manager)
                .run()
                .await
                .map_err(|error| failure(&error))?;
            let security = parse_security(manager, &output.stdout)
                .iter()
                .filter_map(|name| PackageName::parse(name))
                .collect();
            Ok(packages.upgrade(security).command(manager))
        }
        PackageOperation::UpgradeSelected => {
            let installed = installed_packages(executor, manager).await?;
            if let Some(missing) = names.iter().find(|name| !is_installed(&installed, name)) {
                return Err(format!("{} is not installed.", missing.as_str()));
            }
            packages
                .upgrade(names)
                .command(manager)
                .map(Some)
                .ok_or_else(unsupported)
        }
        PackageOperation::Install => {
            let name = single()?;
            let found = packages.available(manager, name.clone()).run().await;
            if !matches!(found, Ok(true)) {
                return Err(format!(
                    "No package called {} is available. Refresh the package index and check the name.",
                    name.as_str()
                ));
            }
            os.package(name.as_str())
                .install()
                .manager(manager)
                .no_remove()
                .command()
                .map(Some)
                .ok_or_else(unsupported)
        }
        PackageOperation::Remove => {
            let name = single()?;
            if let Some(refusal) = preview_removal(executor, manager, name).await?.refusal {
                return Err(refusal);
            }
            os.package(name.as_str())
                .remove()
                .manager(manager)
                .no_autoremove()
                .command()
                .map(Some)
                .ok_or_else(unsupported)
        }
    }
}
