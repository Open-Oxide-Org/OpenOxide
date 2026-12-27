use app::console::queue_due_server_cleanups;
use app::jobs::RunServerCleanup;
use app::models::server_cleanup::{CleanupTarget, ServerCleanupRun, upsert_settings};
use app::models::{AuditLog, Server, ServerTransport, User, Workspace, WorkspaceRole};
use laravel::model::{create, update};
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

async fn teammate(workspace: &Workspace, role: WorkspaceRole) -> laravel::Result<User> {
    let mut user = User::factory().create().await?;
    workspace.join(&user, role).await?;
    update!(user {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    Ok(user)
}

async fn cleanup_audits() -> laravel::Result<Vec<AuditLog>> {
    Ok(AuditLog::query()
        .filter(AuditLog::action.eq("server.cleanup_run"))
        .order_by(AuditLog::id.asc())
        .get()
        .await?)
}

#[laravel::test]
async fn only_owners_and_admins_change_or_run_a_workspace_cleanup(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    let admin = teammate(&workspace, WorkspaceRole::Admin).await?;
    let member = teammate(&workspace, WorkspaceRole::Member).await?;
    let mut server = server_over(&owner, ServerTransport::Agent).await?;
    update!(server {
        workspace_id: Some(workspace.id),
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_cluster_id: Some("c1"),
    })
    .await?;
    let base = format!("/servers/{}/cleanup", server.id);
    let settings = json!({ "enabled": true, "schedule": "0 3 * * *", "targets": ["images"] });
    let targets = json!({ "targets": ["images"] });

    app.put(format!("{base}/settings"))
        .acting_as(&member)
        .json(settings.clone())
        .await
        .assert_forbidden();
    for action in ["run", "cluster"] {
        app.post(format!("{base}/{action}"))
            .acting_as(&member)
            .json(targets.clone())
            .await
            .assert_forbidden();
    }
    assert!(ServerCleanupRun::query().get().await?.is_empty());
    assert!(cleanup_audits().await?.is_empty());

    for user in [&owner, &admin] {
        app.put(format!("{base}/settings"))
            .acting_as(user)
            .json(settings.clone())
            .await
            .assert_ok();
        for action in ["run", "cluster"] {
            app.post(format!("{base}/{action}"))
                .acting_as(user)
                .json(targets.clone())
                .await
                .assert_ok();
        }
    }

    Ok(())
}

#[laravel::test]
async fn manual_runs_are_audited_even_when_they_fail(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_over(&owner, ServerTransport::Agent).await?;

    app.post(format!("/servers/{}/cleanup/run", server.id))
        .acting_as(&owner)
        .json(json!({ "targets": ["images"] }))
        .await
        .assert_ok();

    let audits = cleanup_audits().await?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].category, "infrastructure");
    assert_eq!(audits[0].resource_type, "server");
    let detail = audits[0].metadata.as_deref().unwrap_or_default();
    assert!(detail.contains("images (failed: "), "{detail}");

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
