use app::console::queue_due_server_cleanups;
use app::jobs::RunServerCleanup;
use app::models::server_cleanup::{CleanupTarget, upsert_settings};
use app::models::{Server, ServerTransport, User};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

async fn server_over(owner: &User, transport: ServerTransport) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: transport,
    })
    .await
}

#[laravel::test]
async fn cleanup_is_refused_to_another_user(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = server_over(&owner, ServerTransport::Agent).await?;
    let base = format!("/servers/{}/cleanup", server.id);

    app.get(&base).acting_as(&other).await.assert_forbidden();
    app.put(format!("{base}/settings"))
        .acting_as(&other)
        .json(json!({ "enabled": true, "schedule": "0 3 * * *", "targets": ["images"] }))
        .await
        .assert_forbidden();
    app.post(format!("{base}/run"))
        .acting_as(&other)
        .json(json!({ "targets": ["images"] }))
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn saved_settings_are_read_back(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_over(&owner, ServerTransport::Agent).await?;
    let base = format!("/servers/{}/cleanup", server.id);

    app.put(format!("{base}/settings"))
        .acting_as(&owner)
        .json(json!({ "enabled": true, "schedule": "*/15 2 * * *", "targets": ["images", "build_cache"] }))
        .await
        .assert_ok()
        .assert_json_path("settings.schedule", "*/15 2 * * *");

    app.get(&base)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("available", false)
        .assert_json_path("disk_usage", json!(null))
        .assert_json_path("settings.enabled", true)
        .assert_json_path("settings.schedule", "*/15 2 * * *")
        .assert_json_path("settings.targets", json!(["images", "build_cache"]))
        .assert_json_path("runs", json!([]));

    Ok(())
}

#[laravel::test]
async fn unreadable_schedules_and_empty_targets_are_rejected(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_over(&owner, ServerTransport::Agent).await?;
    let base = format!("/servers/{}/cleanup", server.id);

    for schedule in ["every day", "99 * * * *", "0 0 30 2 *"] {
        app.put(format!("{base}/settings"))
            .acting_as(&owner)
            .json(json!({ "enabled": true, "schedule": schedule, "targets": ["images"] }))
            .await
            .assert_unprocessable();
    }
    app.put(format!("{base}/settings"))
        .acting_as(&owner)
        .json(json!({ "enabled": true, "schedule": "0 3 * * *", "targets": [] }))
        .await
        .assert_unprocessable();
    app.post(format!("{base}/run"))
        .acting_as(&owner)
        .json(json!({ "targets": [] }))
        .await
        .assert_unprocessable();

    Ok(())
}

#[laravel::test]
async fn a_server_without_ssh_records_a_failed_run(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_over(&owner, ServerTransport::Agent).await?;
    let base = format!("/servers/{}/cleanup", server.id);

    app.post(format!("{base}/run"))
        .acting_as(&owner)
        .json(json!({ "targets": ["networks", "images"] }))
        .await
        .assert_ok()
        .assert_json_path("run.status", "failed")
        .assert_json_path("run.trigger", "manual")
        .assert_json_path("run.targets", json!(["images", "networks"]))
        .assert_json_path("reclaimed_bytes", 0)
        .assert_json_path("disk_usage", json!(null));

    app.get(&base)
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("runs.0.status", "failed");

    Ok(())
}

#[laravel::test]
async fn only_due_enabled_cleanups_are_queued(app: Application) -> laravel::Result<()> {
    let _app = app;
    let queue = laravel::queue::fake();
    let owner = User::factory().create().await?;
    let due = server_over(&owner, ServerTransport::Agent).await?;
    let disabled = server_over(&owner, ServerTransport::Agent).await?;
    let never_now = server_over(&owner, ServerTransport::Agent).await?;
    upsert_settings(due.id, true, "* * * * *", vec![CleanupTarget::Images]).await?;
    upsert_settings(disabled.id, false, "* * * * *", vec![CleanupTarget::Images]).await?;
    upsert_settings(never_now.id, true, "0 0 29 2 *", vec![CleanupTarget::Images]).await?;

    queue_due_server_cleanups().await?;

    queue.assert_pushed_times::<RunServerCleanup>(1);

    Ok(())
}
