//! The last output of schedules and backups, and what a cleanup run reported, live in files.

use app::actions::schedules::cancel_run;
use app::models::server_cleanup::{
    CleanupStatus, CleanupTarget, CleanupTrigger, ServerCleanupRun, create_run, finish_run,
};
use app::models::{Schedule, ScheduleScope, ScheduleStatus, Server, User, Workspace};
use app::services::log_files::{self, LogKind};
// The migration names `crate::services`, which has to resolve in this test crate too.
use app::services;
use laravel::db;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

#[path = "../database/migrations/2026_12_29_000400_move_last_outputs_to_files.rs"]
mod move_outputs;

async fn owner() -> laravel::Result<(User, Workspace)> {
    let user = User::factory().create().await?;
    let workspace = Workspace::active(&user).await?.workspace;
    let user = User::query().find_or_fail(user.id).await?;
    Ok((user, workspace))
}

async fn schedule(user: &User, workspace: &Workspace) -> laravel::Result<Schedule> {
    create!(Schedule {
        user_id: user.id,
        workspace_id: Some(workspace.id),
        scope: ScheduleScope::Panel,
        name: "nightly",
        cron_expression: "0 0 * * *",
        command: "true",
    })
    .await
}

async fn server(user: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: user.id,
        name: "edge-1",
        host: "203.0.113.9",
    })
    .await
}

/// The columns a table has, as far as a query naming each can tell.
async fn has_column(sql: &'static str) -> bool {
    db::transaction(async |tx| tx.query(sql).statement().await)
        .await
        .is_ok()
}

#[laravel::test]
async fn the_tables_have_no_column_for_output(_app: Application) -> laravel::Result<()> {
    for sql in [
        "SELECT last_output FROM schedules",
        "SELECT last_output FROM service_backups",
        "SELECT last_output FROM panel_backups",
        "SELECT details_json FROM server_cleanup_runs",
        "SELECT error FROM server_cleanup_runs",
    ] {
        assert!(!has_column(sql).await, "{sql}");
    }
    Ok(())
}

#[laravel::test]
async fn a_schedules_output_is_shown_from_its_file_and_removed_with_it(app: Application) -> laravel::Result<()> {
    let (user, workspace) = owner().await?;
    let mut schedule = schedule(&user, &workspace).await?;
    update!(schedule {
        last_status: Some(ScheduleStatus::Running),
    })
    .await?;

    cancel_run(schedule.id).await?;

    let saved = Schedule::find_or_fail(schedule.id).await?;
    let path = LogKind::Schedule.path(schedule.id);
    assert_eq!(saved.log_path.as_deref(), Some(path.as_str()));
    assert_eq!(saved.last_output().await, "Cancelled.");

    log_files::write(&path, "printed-by-the-script").await?;
    app.get("/schedules")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("printed-by-the-script");

    app.delete(format!("/schedules/{}", schedule.id))
        .acting_as(&user)
        .await
        .assert_redirect_to("/schedules");
    assert!(!log_files::resolve(&path).is_some_and(|file| file.exists()));
    Ok(())
}

#[laravel::test]
async fn a_cleanup_report_is_served_from_its_file(app: Application) -> laravel::Result<()> {
    let (user, _) = owner().await?;
    let server = server(&user).await?;
    let mut run = create_run(server.id, CleanupTrigger::Manual, vec![CleanupTarget::Images]).await?;

    finish_run(
        &mut run,
        CleanupStatus::Failed,
        0,
        Some(serde_json::json!([{ "target": "images" }])),
        Some("images: daemon-stderr".into()),
    )
    .await?;

    let saved = ServerCleanupRun::query().find_or_fail(run.id).await?;
    assert_eq!(saved.log_path, Some(LogKind::CleanupRun.path(run.id)));
    app.get(format!("/servers/{}/cleanup", server.id))
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("daemon-stderr");
    Ok(())
}

#[laravel::test]
async fn upgrading_exports_stored_text_before_dropping_the_columns(_app: Application) -> laravel::Result<()> {
    let (user, workspace) = owner().await?;
    let schedule = schedule(&user, &workspace).await?;
    let server = server(&user).await?;
    let run = create_run(server.id, CleanupTrigger::Manual, vec![CleanupTarget::Images]).await?;
    let untouched = create_run(server.id, CleanupTrigger::Manual, vec![CleanupTarget::Images]).await?;

    // Back to the old shape, holding rows the previous release wrote.
    db::transaction(async |tx| {
        for sql in [
            "ALTER TABLE schedules DROP COLUMN log_path",
            "ALTER TABLE service_backups DROP COLUMN log_path",
            "ALTER TABLE panel_backups DROP COLUMN log_path",
            "ALTER TABLE server_cleanup_runs DROP COLUMN log_path",
            "ALTER TABLE schedules ADD COLUMN last_output TEXT",
            "ALTER TABLE service_backups ADD COLUMN last_output TEXT",
            "ALTER TABLE panel_backups ADD COLUMN last_output TEXT",
            "ALTER TABLE server_cleanup_runs ADD COLUMN details_json TEXT",
            "ALTER TABLE server_cleanup_runs ADD COLUMN error TEXT",
            "UPDATE schedules SET last_output = 'old output'",
        ] {
            tx.query(sql).statement().await?;
        }
        tx.query("UPDATE server_cleanup_runs SET details_json = $1, error = $2 WHERE id = $3")
            .bind(r#"[{"target":"images"}]"#)
            .bind("old error")
            .bind(i64::try_from(run.id).unwrap_or_default())
            .statement()
            .await?;
        move_outputs::migrate(tx).await
    })
    .await?;

    let saved = Schedule::find_or_fail(schedule.id).await?;
    assert_eq!(saved.last_output().await, "old output");
    let log = ServerCleanupRun::query().find_or_fail(run.id).await?.log().await;
    assert_eq!(log.error.as_deref(), Some("old error"));
    assert_eq!(log.details.unwrap_or_default()[0]["target"], "images");
    let empty = ServerCleanupRun::query().find_or_fail(untouched.id).await?;
    assert_eq!(empty.log_path, None);
    assert!(!has_column("SELECT last_output FROM schedules").await);
    Ok(())
}
