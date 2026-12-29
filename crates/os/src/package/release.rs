use crate::exec::CommandExecutor;

use super::PackageManager;

/// apt or dnf, from the `ID` and `ID_LIKE` of `/etc/os-release`.
pub fn manager_for_release(os_release: &str) -> Option<PackageManager> {
    let ids: Vec<&str> = os_release
        .lines()
        .filter_map(|line| line.strip_prefix("ID=").or_else(|| line.strip_prefix("ID_LIKE=")))
        .flat_map(|value| value.trim().trim_matches(['"', '\'']).split_whitespace())
        .collect();
    let any = |names: &[&str]| ids.iter().any(|id| names.contains(id));
    if any(&["debian", "ubuntu"]) {
        Some(PackageManager::Apt)
    } else if any(&["fedora", "rhel", "centos", "rocky", "almalinux"]) {
        Some(PackageManager::Dnf)
    } else {
        None
    }
}

/// The manager it is safe to change packages with. `None` means refuse: an unknown distribution,
/// or one whose tool is missing (such as a yum-only release). Never guesses.
pub async fn detect_manager_strict(executor: &CommandExecutor) -> Option<PackageManager> {
    let os = crate::OsCli::new(executor);
    let release = os.system().distribution().run().await.ok()?;
    let manager = manager_for_release(&release.stdout)?;
    let tool = match manager {
        PackageManager::Apt => "apt-get",
        _ => "dnf",
    };
    os.has_command(tool).run().await.ok()?;
    Some(manager)
}

/// [`detect_manager_strict`], plus apk, which the index can be searched with but not changed.
pub async fn detect_search_manager(executor: &CommandExecutor) -> Option<PackageManager> {
    if let Some(manager) = detect_manager_strict(executor).await {
        return Some(manager);
    }
    crate::OsCli::new(executor).has_command("apk").run().await.ok()?;
    Some(PackageManager::Apk)
}
