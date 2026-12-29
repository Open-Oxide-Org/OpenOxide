use crate::prelude::*;
use crate::runtime::error::host_failure;
use crate::tasks::packages::{PackageChange, PackageLaunch, Protection, RemovalCheck};
use os::exec::CommandExecutor;
use os::package::{
    InstalledPackage, PackageCommand, PackageManager, PackageName, PackageUpgradeSecurityBuilder, RemovalPreview,
    detect_manager_strict, parse_installed, parse_security,
};
use os::service::{RUN_STATE, UnitState, parse_unit_state};

/// Starts `launch` in the transient unit `unit`, its output appended to `log_dir`. No `stdbuf`: its
/// `LD_PRELOAD` leaks into dpkg's hooks and breaks them.
pub(crate) async fn start_unit(unit: String, log_dir: String, launch: PackageLaunch) -> Result<(), String> {
    let unit = &unit;
    let log_dir = &log_dir;
    let launch = &launch;
    let executor = ctx::executor();
    let os = OsCli::new(&executor);
    os.dir(log_dir.as_str())
        .create()
        .run()
        .await
        .map_err(|error| host_failure(&error))?;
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
        _ => Err(host_failure(&error)),
    }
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
                .map_err(|error| host_failure(&error))?;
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
        .map_err(|error| host_failure(&error))?;
    Ok(parse_installed(manager, &output.stdout))
}

pub(crate) fn is_installed(packages: &[InstalledPackage], name: &PackageName) -> bool {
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
        .map_err(|error| host_failure(&error))?;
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
