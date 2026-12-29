use laravel::auth::Authenticated;
use laravel::prelude::*;

use crate::actions;
use crate::events::{AuditRecorded, AuditResource};
use crate::http::handlers::panel_backups;
use crate::models::{PanelBackup, User};

pub async fn store(Authenticated(user): Authenticated<User>) -> laravel::Result<Redirect> {
    panel_backups::owner(&user).await?;
    let Some(backup) = PanelBackup::query().first().await? else {
        return Err(laravel::abort_with(422, "Choose a destination and save first."));
    };

    actions::backups::queue_panel(backup.id).await?;

    AuditRecorded::on(&user, "panel.backup_run", AuditResource::PanelBackup).await;

    Ok(redirect!(panel_backups::show).with("status", "Panel backup queued."))
}
