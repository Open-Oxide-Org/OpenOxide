//! The streams that tell a page a log has grown, so that it never has to ask on a timer.

use app::models::{
    AgentCommand, AgentStatus, Project, Schedule, ScheduleRunRecord, ScheduleScope, ScheduleStatus, Server,
    ServerTransport, Service, ServiceKind, User,
};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

async fn run_of(owner: &User) -> laravel::Result<(Schedule, ScheduleRunRecord)> {
    let schedule = create!(Schedule {
        user_id: owner.id,
        scope: ScheduleScope::Panel,
        name: "nightly",
        cron_expression: "0 0 * * *",
        command: "true",
    })
    .await?;
    let run = create!(ScheduleRunRecord {
        schedule_id: schedule.id,
        run_id: "run-1",
        status: ScheduleStatus::Running,
    })
    .await?;
    Ok((schedule, run))
}

#[laravel::test]
async fn a_run_announces_new_output_and_then_that_it_is_over(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (schedule, mut run) = run_of(&owner).await?;
    let path = LogKind::ScheduleRun.path(run.id);
    log_files::write(&path, "first\n").await?;

    let url = format!("/schedules/{}/runs/{}/log/stream", schedule.id, run.id);
    let watch = async { app.get(&url).acting_as(&owner).await };
    let finish = async {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        log_files::append(&path, "second\n").await?;
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        update!(run {
            status: ScheduleStatus::Succeeded,
        })
        .await?;
        log_files::append(&path, "third\n").await?;
        Ok::<_, laravel::Error>(())
    };
    let (response, written) = tokio::join!(watch, finish);
    written?;

    let body = response.text();
    assert!(body.matches("event: grown").count() >= 2, "{body}");
    assert_eq!(body.matches("event: done").count(), 1, "{body}");
    assert!(!body.contains("second"), "the text stays in the log: {body}");

    Ok(())
}

#[laravel::test]
async fn only_those_who_may_read_a_log_are_told_about_it(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let (schedule, run) = run_of(&owner).await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "vps",
        host: "203.0.113.20",
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "shop",
        slug: "shop",
        description: None::<String>,
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
    })
    .await?;

    for url in [
        format!("/schedules/{}/runs/{}/log/stream", schedule.id, run.id),
        format!("/services/{}/logs/stream", service.id),
    ] {
        app.get(url).acting_as(&other).await.assert_forbidden();
    }

    Ok(())
}

#[laravel::test]
async fn a_host_without_a_link_is_not_followed_through_the_command_queue(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "203.0.113.21",
        transport: ServerTransport::Agent,
    })
    .await?;
    // Connected, but its link is held by some other process.
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "shop",
        slug: "shop",
        description: None::<String>,
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
    })
    .await?;

    let body = app
        .get(format!("/services/{}/logs/stream", service.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .text();

    assert!(body.contains("event: ended"), "{body}");
    assert_eq!(AgentCommand::query().count().await?, 0);
    Ok(())
}

#[laravel::test]
async fn a_journal_is_followed_only_for_those_who_administer_it_and_only_with_a_sound_query(
    app: Application,
) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "203.0.113.22",
    })
    .await?;
    let base = format!("/servers/{}/logs/stream", server.id);

    app.get(&base).acting_as(&other).await.assert_forbidden();
    app.get(format!("{base}?source=unit&unit=--all"))
        .acting_as(&owner)
        .await
        .assert_status(422)
        .assert_see("invalid_log_query");

    Ok(())
}
