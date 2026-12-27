use super::{Session, services, wait};
use crate::args::BackupCommand;
use crate::client::Retry;
use crate::error::{Error, Result};
use crate::output::{self, column};

pub async fn run(session: &Session, command: BackupCommand) -> Result<()> {
    let client = &session.client;
    match command {
        BackupCommand::List { service } => {
            let id = services::resolve(client, &service).await?;
            let backups = client.list(&format!("/v1/services/{id}/backups"), &[]).await?;
            output::list(
                session.json,
                backups,
                &[
                    column("ID", "/id"),
                    column("NAME", "/name"),
                    column("SCHEDULE", "/cron_expression"),
                    column("ENABLED", "/enabled"),
                    column("LAST", "/last_status"),
                    column("DESTINATION", "/destination_id"),
                ],
            );
        }
        BackupCommand::Run { id, wait: options } => {
            let queued = client
                .post(&format!("/v1/backups/{id}/run"), None, Retry::Never)
                .await?;
            let Some(run) = queued["id"].as_u64() else {
                return Err(Error::general("The panel did not say which run it queued."));
            };
            let path = format!("/v1/backups/{id}/runs");
            wait::finish(session, queued, &options, "backup run", async || {
                // Newest first, so the run just queued is on the first page.
                let page = client.get(&path, &[("max_page_size", "100".to_string())]).await?;
                Ok(page["results"]
                    .as_array()
                    .and_then(|runs| runs.iter().find(|item| item["id"].as_u64() == Some(run)))
                    .cloned())
            })
            .await?;
        }
        BackupCommand::Runs { id } => {
            let runs = client.list(&format!("/v1/backups/{id}/runs"), &[]).await?;
            output::list(
                session.json,
                runs,
                &[
                    column("ID", "/id"),
                    column("OPERATION", "/operation"),
                    column("STATUS", "/status"),
                    column("BYTES", "/size_bytes"),
                    column("STARTED", "/started_at"),
                    column("FINISHED", "/finished_at"),
                    column("OBJECT", "/object_key"),
                ],
            );
        }
    }
    Ok(())
}
