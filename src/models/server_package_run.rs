use laravel::db::Json;
use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum PackageOperation {
    Refresh,
    UpgradeSelected,
    UpgradeSecurity,
    UpgradeAll,
    Install,
    Remove,
}

impl PackageOperation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Refresh => "refresh package index",
            Self::UpgradeSelected => "upgrade selected",
            Self::UpgradeSecurity => "upgrade security updates",
            Self::UpgradeAll => "upgrade all",
            Self::Install => "install",
            Self::Remove => "remove",
        }
    }

    pub fn audit_action(self) -> &'static str {
        match self {
            Self::Refresh => "server.packages_refreshed",
            Self::UpgradeSelected | Self::UpgradeSecurity | Self::UpgradeAll => "server.packages_upgraded",
            Self::Install => "server.package_installed",
            Self::Remove => "server.package_removed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum PackageRunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
}

impl PackageRunStatus {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed)
    }
}

/// One package change on a host, carried out by a systemd unit of its own.
#[model]
pub struct ServerPackageRun {
    pub id: u64,
    pub server_id: u64,
    pub user_id: u64,
    pub operation: PackageOperation,
    pub packages: Json<Vec<String>>,
    #[default]
    pub status: PackageRunStatus,
    /// The host unit's name, which is how a restarted worker finds the run again.
    #[serde(skip)]
    pub unit: String,
    /// How far into the host's log the panel has copied.
    #[serde(skip)]
    #[default]
    pub host_offset: i64,
    /// The output stays in the host's log and is read from there, never copied to the panel.
    #[serde(skip)]
    #[default]
    pub log_on_host: bool,
    pub exit_code: Option<i32>,
    pub message: Option<String>,
    #[serde(skip)]
    pub log_path: Option<String>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl ServerPackageRun {
    /// What was asked, as the audit log writes it.
    pub fn summary(&self) -> String {
        let names = self.packages.0.join(", ");
        let summary = match names.is_empty() {
            true => self.operation.label().to_string(),
            false => format!("{} {names}", self.operation.label()),
        };
        summary.chars().take(400).collect()
    }
}
