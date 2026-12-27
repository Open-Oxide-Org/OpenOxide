//! Schedules, cleanup and inspection travel as scripts over a live agent link; SSH is used only
//! while no agent is linked, and a host that refuses shells runs nothing.

mod support;

use app::jobs::RunSchedule;
use app::models::server_cleanup::{CleanupStatus, CleanupTarget, CleanupTrigger};
use app::models::{Schedule, ScheduleScope, ScheduleStatus, Server, ServerTransport, User};
use app::services::server::cleanup::run_cleanup;
use app::services::server::executor::ServerExecutor;
use app::services::server::inspection::{Inspected, firewall};
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{spawn_host, tunnel_listener, wait_until_live};
use tokio::sync::oneshot;

async fn owner(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Script Owner",
        email: email,
        password: "password123",
    })
    .await
}

async fn server_for(user: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: user.id,
        name: "edge",
        host: "192.0.2.20",
        agent_token: Some("s3cret"),
    })
    .await
}

async fn link(server: &Server, allow_shell: bool) -> (Server, oneshot::Sender<()>) {
    let address = tunnel_listener().await;
    let config = HostConfig {
        allow_shell,
        ..HostConfig::default()
    };
    let power = spawn_host(address, format!("{}.s3cret", server.id), "edge-1", config);
    (wait_until_live(server.id).await, power)
}

/// No SSH key exists, so a run can only succeed over the tunnel.
#[laravel::test]
async fn a_server_schedule_runs_over_the_tunnel(app: Application) -> laravel::Result<()> {
    let user = owner("tunnel-schedule@example.com").await?;
    let (server, _power) = link(&server_for(&user).await?, true).await;
    let mut schedule = create!(Schedule {
        user_id: user.id,
        scope: ScheduleScope::Server,
        server_id: Some(server.id),
        name: "report",
        cron_expression: "0 0 * * *",
        command: "",
        script: Some("echo from-$((20 + 22))"),
    })
    .await?;
    update!(schedule {
        last_status: Some(ScheduleStatus::Queued),
        run_id: Some("tunnel"),
    })
    .await?;

    app.job(RunSchedule {
        schedule_id: schedule.id,
        run_id: "tunnel".into(),
    })
    .await
    .assert_succeeded();

    let ran = Schedule::find_or_fail(schedule.id).await?;
    assert_eq!(
        ran.last_status,
        Some(ScheduleStatus::Succeeded),
        "{:?}",
        ran.last_output
    );
    assert!(ran.last_output.unwrap_or_default().contains("from-42"));
    Ok(())
}

#[laravel::test]
async fn a_host_without_shells_refuses_scripts(_app: Application) -> laravel::Result<()> {
    let user = owner("refused@example.com").await?;
    let (server, _power) = link(&server_for(&user).await?, false).await;

    let refused = ServerExecutor::new(&server)
        .unwrap()
        .script_executor()
        .await
        .unwrap_err();
    assert!(refused.contains("shell capability is disabled"), "{refused}");

    let Inspected::Unavailable { reason } = firewall(&server).await else {
        panic!("inspection must not run on a host that refuses shells");
    };
    assert!(reason.contains("shell capability is disabled"), "{reason}");

    let outcome = run_cleanup(&server, &[CleanupTarget::Networks], CleanupTrigger::Manual)
        .await
        .map_err(|error| laravel::Error::msg(error.to_string()))?;
    assert_eq!(outcome.run.status, CleanupStatus::Failed);
    Ok(())
}

#[laravel::test]
async fn scripts_use_ssh_only_while_no_agent_is_linked(_app: Application) -> laravel::Result<()> {
    let user = owner("offline@example.com").await?;
    let mut server = server_for(&user).await?;

    let error = ServerExecutor::new(&server)
        .unwrap()
        .script_executor()
        .await
        .unwrap_err();
    assert!(error.contains("no SSH key"), "{error}");

    update!(server {
        transport: ServerTransport::Agent
    })
    .await?;
    assert_eq!(ServerExecutor::new(&server).unwrap_err(), "Agent is not connected.");
    Ok(())
}
