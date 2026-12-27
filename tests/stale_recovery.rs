//! A worker that dies must not leave a deployment or schedule run blocking the next one.

use app::actions::recovery::recover_stale;
use app::actions::schedules::queue_run;
use app::actions::{self};
use app::models::{
    Deployment, DeploymentStatus, Project, Schedule, ScheduleRunRecord, ScheduleScope, ScheduleStatus, Server, Service,
    ServiceKind, ServiceStatus, User,
};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

async fn fixture() -> laravel::Result<(User, Server, Service)> {
    let user = create!(User {
        name: "Owner",
        email: "stale@example.com",
        password: "password123",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "stale",
        slug: "stale",
        description: None::<String>,
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "db",
        kind: ServiceKind::Database,
        image: Some("postgres:18"),
        port: 5432,
    })
    .await?;

    Ok((user, server, service))
}

fn minutes_ago(minutes: i64) -> Timestamp {
    (laravel::now() - minutes.minutes()).into()
}

async fn deployment(service: &Service, status: DeploymentStatus, seen: Timestamp) -> laravel::Result<Deployment> {
    let mut deployment = create!(Deployment {
        service_id: service.id,
        status: status,
    })
    .await?;
    update!(deployment {
        started_at: (status == DeploymentStatus::Running).then_some(seen),
        created_at: seen,
        updated_at: seen,
    })
    .await?;
    Ok(deployment)
}

async fn run_of(user: &User, server: &Server, status: ScheduleStatus, seen: Timestamp) -> laravel::Result<Schedule> {
    let mut schedule = create!(Schedule {
        user_id: user.id,
        scope: ScheduleScope::Server,
        server_id: Some(server.id),
        name: "tick",
        cron_expression: "* * * * *",
        command: "",
        script: Some("true"),
    })
    .await?;
    update!(schedule {
        last_status: Some(status),
        run_id: Some("lost-run"),
        updated_at: seen,
    })
    .await?;
    let mut run = create!(ScheduleRunRecord {
        schedule_id: schedule.id,
        run_id: "lost-run",
        status: status,
    })
    .await?;
    update!(run { updated_at: seen }).await?;
    Ok(schedule)
}

#[laravel::test]
async fn an_orphaned_deployment_is_failed_and_the_next_one_is_accepted(_app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (user, _, mut service) = fixture().await?;
    update!(service {
        status: ServiceStatus::Building,
    })
    .await?;
    let orphan = deployment(&service, DeploymentStatus::Running, minutes_ago(10)).await?;
    assert!(actions::deployments::start(&user, &service, None).await.is_err());

    recover_stale().await?;

    let orphan = Deployment::find_or_fail(orphan.id).await?;
    assert_eq!(orphan.status, DeploymentStatus::Failed);
    assert!(orphan.finished_at.is_some());
    let logs = orphan.logs().await;
    assert!(logs.contains("stopped responding") && !logs.contains("::"), "{logs}");
    assert_eq!(Service::find_or_fail(service.id).await?.status, ServiceStatus::Failed);
    let next = actions::deployments::start(&user, &service, None).await?;
    assert_eq!(next.status, DeploymentStatus::Queued);
    Ok(())
}

#[laravel::test]
async fn a_deployment_no_worker_picked_up_is_failed(_app: Application) -> laravel::Result<()> {
    let (_, _, service) = fixture().await?;
    let unstarted = deployment(&service, DeploymentStatus::Queued, minutes_ago(90)).await?;

    recover_stale().await?;

    let unstarted = Deployment::find_or_fail(unstarted.id).await?;
    assert_eq!(unstarted.status, DeploymentStatus::Failed);
    assert!(unstarted.logs().await.contains("no worker picked it up"));
    Ok(())
}

#[laravel::test]
async fn live_and_waiting_deployments_are_left_alone(_app: Application) -> laravel::Result<()> {
    let (_, _, service) = fixture().await?;
    let mut running = deployment(&service, DeploymentStatus::Running, minutes_ago(1)).await?;
    // Started long ago but still reporting, as a slow image pull does.
    update!(running {
        started_at: Some(minutes_ago(25)),
        updated_at: minutes_ago(1),
    })
    .await?;
    let waiting = deployment(&service, DeploymentStatus::Queued, minutes_ago(20)).await?;

    recover_stale().await?;

    assert_eq!(
        Deployment::find_or_fail(running.id).await?.status,
        DeploymentStatus::Running
    );
    assert_eq!(
        Deployment::find_or_fail(waiting.id).await?.status,
        DeploymentStatus::Queued
    );
    Ok(())
}

#[laravel::test]
async fn an_orphaned_schedule_run_is_cleared_and_the_next_one_is_queued(_app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (user, server, _) = fixture().await?;
    let schedule = run_of(&user, &server, ScheduleStatus::Running, minutes_ago(5)).await?;
    assert!(queue_run(schedule.id).await.is_err());

    recover_stale().await?;

    let cleared = Schedule::find_or_fail(schedule.id).await?;
    assert_eq!(cleared.last_status, Some(ScheduleStatus::Failed));
    let runs = ScheduleRunRecord::query().get().await?;
    assert_eq!(runs[0].status, ScheduleStatus::Failed);
    assert!(runs[0].output().await.contains("stopped responding"));

    queue_run(schedule.id).await?;
    let queued = Schedule::find_or_fail(schedule.id).await?;
    assert_eq!(queued.last_status, Some(ScheduleStatus::Queued));
    Ok(())
}

#[laravel::test]
async fn a_live_schedule_run_is_left_alone(_app: Application) -> laravel::Result<()> {
    let (user, server, _) = fixture().await?;
    let schedule = run_of(&user, &server, ScheduleStatus::Running, minutes_ago(1)).await?;

    recover_stale().await?;

    let live = Schedule::find_or_fail(schedule.id).await?;
    assert_eq!(live.last_status, Some(ScheduleStatus::Running));
    assert_eq!(
        ScheduleRunRecord::query().get().await?[0].status,
        ScheduleStatus::Running
    );
    Ok(())
}
