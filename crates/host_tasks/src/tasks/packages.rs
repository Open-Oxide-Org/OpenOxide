//! A package change: planned against what the host says right now, then started in a systemd unit of
//! its own, which neither the panel nor the agent can stop half way. Following it is the panel's.

use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::package::{
    InstalledPackage, PackageCommand, PackageManager, PackageName, PackageUpgradeSecurityBuilder, RemovalPreview,
    detect_manager_strict, parse_installed, parse_security,
};
use os::service::{RUN_STATE, UnitState, parse_unit_state};
use serde::{Deserialize, Serialize};

use crate::{ctx, host_task};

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

/// Why a package may not be removed, as the caller's protected list has it.
pub type Protection<'a> = &'a (dyn Fn(&str) -> Option<String> + Sync);

/// A removal the panel already looked over, and everything it agreed may go.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovalCheck {
    pub removes: Vec<String>,
    /// Why it is refused; absent when it may go ahead.
    pub refusal: Option<String>,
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

fn package_failure(error: &ExecError) -> String {
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => stderr.trim().to_string(),
        other => other.to_string(),
    }
}

/// The manager this host's packages may be changed with, or why they may not be.
pub async fn package_support(executor: &CommandExecutor) -> Result<PackageManager, String> {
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

pub async fn installed_on(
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
        .map_err(|error| package_failure(&error))?;
    Ok(parse_installed(manager, &output.stdout))
}

fn is_installed(packages: &[InstalledPackage], name: &PackageName) -> bool {
    let arch = name.as_str().split_once(':').map(|(_, arch)| arch);
    packages
        .iter()
        .any(|package| package.name == name.base() && arch.is_none_or(|arch| package.arch == arch))
}

/// Looks at what removing `name` would take, and refuses if any of it is protected.
pub async fn check_removal(
    executor: &CommandExecutor,
    manager: PackageManager,
    name: &PackageName,
    protection: Protection<'_>,
) -> Result<RemovalCheck, String> {
    let mut check = RemovalCheck {
        removes: Vec::new(),
        refusal: protection(name.as_str()),
    };
    if check.refusal.is_some() {
        return Ok(check);
    }
    if !is_installed(&installed_on(executor, manager).await?, name) {
        check.refusal = Some(format!("{} is not installed.", name.as_str()));
        return Ok(check);
    }
    let preview = OsCli::new(executor)
        .package_api()
        .preview_remove(manager, name.clone())
        .run()
        .await
        .map_err(|error| package_failure(&error))?;
    match preview {
        RemovalPreview::Removes(names) => {
            check.refusal = match names.is_empty() {
                true => Some("The package manager did not say what it would remove.".into()),
                false => names.iter().find_map(|name| protection(name)),
            };
            check.removes = names;
        }
        RemovalPreview::NeededBy(explanation) => {
            check.refusal = Some(format!("Other installed packages need it:\n{explanation}"));
        }
    }
    Ok(check)
}

/// The command for a change, checked against the host as it is now. `None` when nothing needs doing.
pub async fn package_command(
    executor: &CommandExecutor,
    manager: PackageManager,
    change: PackageChange,
    names: &[String],
    protection: Protection<'_>,
) -> Result<Option<PackageCommand>, String> {
    let names: Vec<PackageName> = names
        .iter()
        .map(|name| PackageName::parse(name).ok_or_else(|| format!("{name:?} is not a package name.")))
        .collect::<Result<_, _>>()?;
    let os = OsCli::new(executor);
    let packages = os.package_api();
    let single = || names.first().ok_or_else(|| "No package was named.".to_string());
    let unsupported = || "This package manager cannot do that.".to_string();

    match change {
        PackageChange::Refresh => packages.refresh_index(manager).map(Some).ok_or_else(unsupported),
        PackageChange::UpgradeAll => packages
            .upgrade_all()
            .manager(manager)
            .command()
            .map(Some)
            .ok_or_else(unsupported),
        PackageChange::UpgradeSecurity if manager == PackageManager::Dnf => {
            Ok(PackageUpgradeSecurityBuilder::command(manager))
        }
        PackageChange::UpgradeSecurity => {
            let output = packages
                .list_security(manager)
                .run()
                .await
                .map_err(|error| package_failure(&error))?;
            let security = parse_security(manager, &output.stdout)
                .iter()
                .filter_map(|name| PackageName::parse(name))
                .collect();
            Ok(packages.upgrade(security).command(manager))
        }
        PackageChange::UpgradeSelected => {
            let installed = installed_on(executor, manager).await?;
            if let Some(missing) = names.iter().find(|name| !is_installed(&installed, name)) {
                return Err(format!("{} is not installed.", missing.as_str()));
            }
            packages
                .upgrade(names)
                .command(manager)
                .map(Some)
                .ok_or_else(unsupported)
        }
        PackageChange::Install => {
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
        PackageChange::Remove => {
            let name = single()?;
            if let Some(refusal) = check_removal(executor, manager, name, protection).await?.refusal {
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

/// Plans a change on the host. `protected` names the packages among `packages`, or among what a
/// removal would take, that must stay; the host refuses a removal that touches one.
#[host_task]
pub async fn plan_package_change(
    change: PackageChange,
    packages: Vec<String>,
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

/// One entry of the panel's protected list, sent with the change it guards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedMatch {
    pub pattern: NamePattern,
    /// What the package belongs to, as the refusal says it.
    pub group: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub enum NamePattern {
    Exact(String),
    Prefix(String),
    Suffix(String),
}

impl ProtectedMatch {
    fn matches(&self, name: &str) -> bool {
        // An architecture suffix (`libc6:amd64`) names the same package.
        let name = name.split_once(':').map_or(name, |(base, _)| base).to_ascii_lowercase();
        match &self.pattern {
            NamePattern::Exact(text) => name == *text,
            NamePattern::Prefix(text) => name.starts_with(text.as_str()),
            NamePattern::Suffix(text) => name.ends_with(text.as_str()),
        }
    }
}

/// Starts `launch` in the transient unit `unit`, its output appended to `log_dir`. No `stdbuf`: its
/// `LD_PRELOAD` leaks into dpkg's hooks and breaks them.
#[host_task]
pub async fn start_package_unit(unit: String, log_dir: String, launch: PackageLaunch) -> Result<(), String> {
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    os.dir(log_dir.as_str())
        .create()
        .run()
        .await
        .map_err(|error| package_failure(&error))?;
    let mut service = os
        .service_api()
        .transient(unit.as_str(), launch.program.as_str())
        .args(launch.args.iter().cloned())
        .remain_after_exit()
        .append_output_to(format!("{log_dir}/{unit}.log"))
        // dnf is Python.
        .setenv("PYTHONUNBUFFERED", "1");
    for (key, value) in &launch.env {
        service = service.setenv(key.as_str(), value.as_str());
    }
    let Err(error) = service.run().await else {
        return Ok(());
    };
    // The reply can be lost after systemd has already started it.
    let state = os.service(format!("{unit}.service")).show(RUN_STATE).run().await;
    match state.map(|output| parse_unit_state(&output.stdout)) {
        Ok(UnitState::Running | UnitState::Finished { .. }) => Ok(()),
        _ => Err(package_failure(&error)),
    }
}
