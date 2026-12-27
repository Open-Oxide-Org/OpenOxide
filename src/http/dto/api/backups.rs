use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::http::dto::schedules::CronExpression;
use crate::http::dto::services::{BackupFileName, ComposeServiceName, DatabaseName, KeyPrefix, SaveServiceBackup};
use crate::jobs::BackupOperation;
use crate::models::{ScheduleStatus, ServiceBackup, ServiceBackupRun};

#[laravel::input]
#[validate(authenticated)]
pub struct PatchBackup {
    pub destination_id: Sometimes<Option<u64>>,
    #[validate(required, max_length(120))]
    pub name: Sometimes<String>,
    #[validate(max_length(255))]
    pub volume_name: Sometimes<Option<String>>,
    #[validate(KeyPrefix)]
    pub prefix: Sometimes<Option<String>>,
    #[validate(BackupFileName)]
    pub file_name: Sometimes<Option<String>>,
    #[validate(DatabaseName)]
    pub database_name: Sometimes<Option<String>>,
    #[validate(ComposeServiceName)]
    pub compose_service: Sometimes<Option<String>>,
    #[validate(one_of(["postgres", "mysql", "mariadb", "mongo"]))]
    pub db_type: Sometimes<Option<String>>,
    #[validate(max_length(64))]
    pub db_user: Sometimes<Option<String>>,
    /// Left out or empty keeps the stored password.
    #[validate(max_length(255))]
    pub db_password: Option<String>,
    #[validate(max_length(64), CronExpression)]
    pub cron_expression: Sometimes<String>,
    #[validate(between(0, 1000))]
    pub keep_latest: Sometimes<i32>,
    pub turn_off: Sometimes<bool>,
    pub enabled: Sometimes<bool>,
}

impl PatchBackup {
    /// The whole definition after this patch: what it leaves out keeps the stored value.
    pub fn onto(self, backup: &ServiceBackup) -> SaveServiceBackup {
        macro_rules! or_stored {
            ($field:ident) => {
                self.$field.present().unwrap_or(&backup.$field).clone()
            };
        }
        SaveServiceBackup {
            destination_id: or_stored!(destination_id),
            name: or_stored!(name),
            volume_name: self
                .volume_name
                .present()
                .cloned()
                .unwrap_or_else(|| Some(backup.volume_name.clone())),
            prefix: or_stored!(prefix),
            file_name: or_stored!(file_name),
            database_name: or_stored!(database_name),
            compose_service: or_stored!(compose_service),
            db_type: or_stored!(db_type),
            db_user: or_stored!(db_user),
            db_password: self.db_password,
            cron_expression: or_stored!(cron_expression),
            keep_latest: or_stored!(keep_latest),
            turn_off: or_stored!(turn_off),
            enabled: or_stored!(enabled),
        }
    }
}

/// The database password is write-only.
#[derive(Serialize)]
pub struct BackupResource {
    pub id: u64,
    pub service_id: u64,
    pub destination_id: Option<u64>,
    pub name: String,
    pub volume_name: String,
    pub prefix: Option<String>,
    pub file_name: Option<String>,
    pub database_name: Option<String>,
    pub compose_service: Option<String>,
    pub db_type: Option<String>,
    pub db_user: Option<String>,
    pub has_db_password: bool,
    pub cron_expression: String,
    pub keep_latest: i32,
    pub turn_off: bool,
    pub enabled: bool,
    pub last_status: Option<ScheduleStatus>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<ServiceBackup> for BackupResource {
    fn from(backup: ServiceBackup) -> Self {
        Self {
            id: backup.id,
            service_id: backup.service_id,
            destination_id: backup.destination_id,
            name: backup.name,
            volume_name: backup.volume_name,
            prefix: backup.prefix,
            file_name: backup.file_name,
            database_name: backup.database_name,
            compose_service: backup.compose_service,
            db_type: backup.db_type,
            db_user: backup.db_user,
            has_db_password: backup.db_password_encrypted.is_some(),
            cron_expression: backup.cron_expression,
            keep_latest: backup.keep_latest,
            turn_off: backup.turn_off,
            enabled: backup.enabled,
            last_status: backup.last_status,
            created_at: backup.created_at,
            updated_at: backup.updated_at,
        }
    }
}

#[derive(Serialize)]
pub struct BackupRunResource {
    pub id: u64,
    pub backup_id: u64,
    pub operation: BackupOperation,
    pub status: ScheduleStatus,
    pub destination_id: Option<u64>,
    pub object_key: Option<String>,
    pub size_bytes: Option<i64>,
    pub volume_name: Option<String>,
    pub database_name: Option<String>,
    pub pruned: bool,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

impl From<ServiceBackupRun> for BackupRunResource {
    fn from(run: ServiceBackupRun) -> Self {
        Self {
            id: run.id,
            backup_id: run.service_backup_id,
            operation: run.operation,
            status: run.status,
            destination_id: run.destination_id,
            object_key: run.object_key,
            size_bytes: run.size_bytes,
            volume_name: run.volume_name,
            database_name: run.database_name,
            pruned: run.pruned,
            started_at: run.started_at,
            finished_at: run.finished_at,
            created_at: run.created_at,
        }
    }
}
