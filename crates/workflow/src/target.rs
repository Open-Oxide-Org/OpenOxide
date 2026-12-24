use serde::{Deserialize, Serialize};

/// What a resource node does, named by the resource it acts on. The host looks the id up and checks
/// it belongs to the workspace before running anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "resource", rename_all = "snake_case")]
pub enum ResourceTarget {
    Certificate { id: u64, action: CertificateAction },
    DnsZone { id: u64, action: DnsZoneAction },
    Service { id: u64, action: ServiceTask },
    PanelBackup { action: PanelBackupAction },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CertificateAction {
    /// Issues a fresh pair for the same names and installs it.
    Renew,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsZoneAction {
    /// Pulls the zone's records from the provider.
    SyncRecords,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceTask {
    /// Goes back to the deployment before the one that is running.
    Rollback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelBackupAction {
    Run,
}
