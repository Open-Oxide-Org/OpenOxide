use laravel::db::Transaction;

use crate::services::log_files::{self, LogKind};

struct Source {
    kind: LogKind,
    select: &'static str,
    update: &'static str,
}

const SCHEDULES: Source = Source {
    kind: LogKind::Schedule,
    select: "SELECT id, last_output FROM schedules \
             WHERE last_output IS NOT NULL AND id > $1 ORDER BY id LIMIT 200",
    update: "UPDATE schedules SET log_path = $1 WHERE id = $2",
};

const SERVICE_BACKUPS: Source = Source {
    kind: LogKind::ServiceBackup,
    select: "SELECT id, last_output FROM service_backups \
             WHERE last_output IS NOT NULL AND id > $1 ORDER BY id LIMIT 200",
    update: "UPDATE service_backups SET log_path = $1 WHERE id = $2",
};

const PANEL_BACKUPS: Source = Source {
    kind: LogKind::PanelBackup,
    select: "SELECT id, last_output FROM panel_backups \
             WHERE last_output IS NOT NULL AND id > $1 ORDER BY id LIMIT 200",
    update: "UPDATE panel_backups SET log_path = $1 WHERE id = $2",
};

/// The last output of a schedule or backup, and a cleanup run's details and error, move into log
/// files; the tables keep only the file's path. Text already stored is exported before its column
/// is dropped.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for table in ["schedules", "service_backups", "panel_backups", "server_cleanup_runs"] {
        tx.schema()
            .alter(table, |table| {
                table.string("log_path").nullable();
            })
            .await?;
    }
    for source in [SCHEDULES, SERVICE_BACKUPS, PANEL_BACKUPS] {
        export_last_output(tx, &source).await?;
    }
    export_cleanup_runs(tx).await?;

    for (table, column) in [
        ("schedules", "last_output"),
        ("service_backups", "last_output"),
        ("panel_backups", "last_output"),
        ("server_cleanup_runs", "details_json"),
        ("server_cleanup_runs", "error"),
    ] {
        tx.schema()
            .alter(table, |table| {
                table.drop_column(column);
            })
            .await?;
    }
    Ok(())
}

async fn export_last_output(tx: &mut Transaction<'_>, source: &Source) -> laravel::Result<()> {
    let mut after = 0i64;
    loop {
        let rows: Vec<(i64, String)> = tx.query(source.select).bind(after).select_as().await?;
        let Some((last, _)) = rows.last() else {
            return Ok(());
        };
        after = *last;
        for (id, output) in rows {
            export(tx, source.kind, source.update, id, &output).await?;
        }
    }
}

async fn export_cleanup_runs(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut after = 0i64;
    loop {
        let rows: Vec<(i64, Option<String>, Option<String>)> = tx
            .query(
                "SELECT id, details_json, error FROM server_cleanup_runs \
                 WHERE (details_json IS NOT NULL OR error IS NOT NULL) AND id > $1 ORDER BY id LIMIT 200",
            )
            .bind(after)
            .select_as()
            .await?;
        let Some((last, ..)) = rows.last() else {
            return Ok(());
        };
        after = *last;
        for (id, details, error) in rows {
            // Details that are not JSON are kept as a string rather than stopping the upgrade.
            let details =
                details.map(|text| serde_json::from_str(&text).unwrap_or_else(|_| serde_json::Value::String(text)));
            let log = serde_json::json!({ "details": details, "error": error });
            let update = "UPDATE server_cleanup_runs SET log_path = $1 WHERE id = $2";
            export(tx, LogKind::CleanupRun, update, id, &log.to_string()).await?;
        }
    }
}

async fn export(
    tx: &mut Transaction<'_>,
    kind: LogKind,
    update: &'static str,
    id: i64,
    text: &str,
) -> laravel::Result<()> {
    let path = kind.path(id.unsigned_abs());
    log_files::write(&path, text).await?;
    tx.query(update).bind(path).bind(id).statement().await?;
    Ok(())
}
