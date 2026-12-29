use app::models::server_cleanup::{
    CleanupStatus, CleanupTarget, CleanupTrigger, DEFAULT_SCHEDULE, ServerCleanupRun, ServerCleanupSettings,
    create_run, finish_run, get_or_default_settings, is_valid_schedule, list_enabled_settings, list_runs_for_server,
    upsert_settings,
};
use app::models::{Server, User};
use laravel::db::{self, values};
use laravel::model::create;
use laravel::testing::prelude::*;

async fn server_named(owner: &User, name: &str) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: name,
        host: "203.0.113.30",
    })
    .await
}

#[test]
fn targets_round_trip_through_their_names() {
    for target in CleanupTarget::all() {
        assert_eq!(target.to_string().parse(), Ok(target));
        assert_eq!(serde_json::to_value(target).unwrap(), target.to_string());
    }
    assert_eq!(CleanupTarget::BuildCache.to_string(), "build_cache");
    assert!("secrets".parse::<CleanupTarget>().is_err());
    assert_eq!(CleanupTarget::all().len(), 5);
    assert!(!CleanupTarget::all_safe().contains(&CleanupTarget::Volumes));
}

#[laravel::test]
async fn only_schedules_that_can_fire_are_valid(_app: Application) {
    assert!(is_valid_schedule(DEFAULT_SCHEDULE));
    assert!(is_valid_schedule("*/15 * * * 1-5"));
    assert!(!is_valid_schedule(""));
    assert!(!is_valid_schedule("0 3 * *"));
    assert!(!is_valid_schedule("0 0 3 * * *"));
    assert!(!is_valid_schedule("99 3 * * *"));
}

#[laravel::test]
async fn the_table_defaults_match_the_unsaved_settings(_app: Application) -> laravel::Result<()> {
    let server = server_named(&User::factory().create().await?, "defaults").await?;
    let unsaved = get_or_default_settings(server.id).await?;
    assert!(ServerCleanupSettings::find(server.id).await?.is_none());

    db::table("server_cleanup_settings")
        .insert([values! { server_id: server.id, updated_at: laravel::now() }])
        .await?;
    let stored = get_or_default_settings(server.id).await?;

    assert_eq!(stored.enabled, unsaved.enabled);
    assert_eq!(stored.schedule, unsaved.schedule);
    assert_eq!(stored.targets.0, unsaved.targets.0);
    assert_eq!(stored.targets.0, CleanupTarget::all_safe());
    Ok(())
}

#[laravel::test]
async fn upserting_keeps_one_row_and_the_last_run(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_named(&owner, "one").await?;
    let other = server_named(&owner, "two").await?;

    upsert_settings(server.id, true, "0 1 * * *", vec![CleanupTarget::Images]).await?;
    upsert_settings(other.id, false, DEFAULT_SCHEDULE, CleanupTarget::all_safe()).await?;
    let mut run = create_run(server.id, CleanupTrigger::Schedule, vec![CleanupTarget::Images]).await?;
    finish_run(&mut run, CleanupStatus::Succeeded, 4096, None, None).await?;
    let saved = upsert_settings(server.id, true, "0 2 * * *", vec![CleanupTarget::Volumes]).await?;

    assert_eq!(saved.schedule, "0 2 * * *");
    assert_eq!(saved.targets.0, vec![CleanupTarget::Volumes]);
    assert_eq!(saved.last_status, Some(CleanupStatus::Succeeded));
    assert_eq!(saved.last_reclaimed_bytes, Some(4096));
    assert!(saved.last_run_at.is_some());
    assert_eq!(ServerCleanupSettings::query().count().await?, 2);
    let enabled = list_enabled_settings().await?;
    assert_eq!(enabled.iter().map(|s| s.server_id).collect::<Vec<_>>(), [server.id]);
    Ok(())
}

#[laravel::test]
async fn runs_are_finished_and_listed_newest_first(_app: Application) -> laravel::Result<()> {
    let server = server_named(&User::factory().create().await?, "runs").await?;

    let mut first = create_run(server.id, CleanupTrigger::Manual, CleanupTarget::all()).await?;
    assert_eq!(first.status, CleanupStatus::Running);
    assert_eq!(first.reclaimed_bytes, 0);
    assert!(first.finished_at.is_none());
    finish_run(
        &mut first,
        CleanupStatus::Failed,
        12,
        Some(serde_json::json!({ "images": 12 })),
        Some("daemon unreachable".into()),
    )
    .await?;
    let second = create_run(server.id, CleanupTrigger::Schedule, vec![CleanupTarget::Networks]).await?;

    let runs = list_runs_for_server(server.id, 10).await?;
    assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [second.id, first.id]);
    let finished = &runs[1];
    assert_eq!(finished.trigger, CleanupTrigger::Manual);
    assert_eq!(finished.status, CleanupStatus::Failed);
    assert_eq!(finished.targets.0, CleanupTarget::all());
    let log = finished.log().await;
    assert_eq!(log.details.unwrap()["images"], 12);
    assert_eq!(log.error.as_deref(), Some("daemon unreachable"));
    assert!(finished.finished_at.is_some());
    assert_eq!(list_runs_for_server(server.id, 1).await?.len(), 1);
    // A run of a server without saved settings does not create them.
    assert!(ServerCleanupSettings::find(server.id).await?.is_none());
    Ok(())
}

#[laravel::test]
async fn deleting_a_server_deletes_its_settings_and_runs(_app: Application) -> laravel::Result<()> {
    let server = server_named(&User::factory().create().await?, "gone").await?;
    upsert_settings(server.id, true, DEFAULT_SCHEDULE, CleanupTarget::all_safe()).await?;
    create_run(server.id, CleanupTrigger::Manual, CleanupTarget::all_safe()).await?;

    server.delete().await?;

    assert_eq!(ServerCleanupSettings::query().count().await?, 0);
    assert_eq!(ServerCleanupRun::query().count().await?, 0);
    Ok(())
}
