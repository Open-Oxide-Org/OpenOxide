use app::events::DeploymentLogAppended;
use app::jobs::deploy_log::DeployLog;
use app::models::{Deployment, DeploymentStatus, Project, Server, Service, User};
use app::services::deploy::follow_until_idle;
use laravel::model::create;
use laravel::testing::prelude::*;
use os::exec::{ExecExitStatus, ExecStreamEvent};
use std::time::Duration;

async fn running_deployment(owner: &User) -> laravel::Result<Deployment> {
    let server = create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "shop",
        slug: "shop",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
    })
    .await?;
    create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Running,
    })
    .await
}

#[laravel::test]
async fn live_output_is_saved_and_broadcast_as_deltas(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let deployment = running_deployment(&owner).await?;
    let broadcasts = laravel::broadcast::fake();

    let mut log = DeployLog::new(deployment.id, vec!["hunter22".into()]).for_user(owner.id);
    log.step("Building").await;
    // A secret split across chunks is only emitted once its line is whole, and masked.
    log.output_live("token hun").await;
    log.output_live("ter22 done\nnext").await;
    log.flush().await;

    let saved = Deployment::query().find_or_fail(deployment.id).await?;
    assert_eq!(saved.logs().await, "==> Building\ntoken ******** done\nnext\n");

    let records = broadcasts.broadcast_named("deployment.log");
    assert!(!records.is_empty());
    assert_eq!(records[0].channels, [format!("private-user.{}", owner.id)]);
    broadcasts.assert_broadcasted_times::<DeploymentLogAppended>(records.len());

    Ok(())
}

#[laravel::test]
async fn log_delta_endpoint_returns_only_new_bytes(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let stranger = User::factory().create().await?;
    let deployment = running_deployment(&owner).await?;
    let mut log = DeployLog::new(deployment.id, Vec::new());
    log.step("One").await;
    log.step("Two").await;

    let url = format!("/deployments/{}/logs?from=8", deployment.id);
    app.get(&url)
        .header("accept", "application/json")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("text", "==> Two\n")
        .assert_json_path("offset", 16)
        .assert_json_path("done", false);
    app.get(&url).acting_as(&stranger).await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn a_line_printed_before_a_silent_step_is_saved_while_the_command_still_runs(
    _app: Application,
) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let deployment = running_deployment(&owner).await?;
    let mut log = DeployLog::new(deployment.id, Vec::new());
    log.step("Pulling").await;

    let id = deployment.id;
    let mut seen = String::new();
    follow_until_idle(&mut log, Duration::from_secs(60), |sender| {
        let seen = &mut seen;
        async move {
            let _ = sender.send(ExecStreamEvent::Stdout(b"layer 1\nhalf".to_vec())).await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Ok(saved) = Deployment::query().find_or_fail(id).await {
                *seen = saved.logs().await;
            }
            Ok(ExecExitStatus::Agent(0))
        }
    })
    .await
    .expect("the command succeeds");

    assert_eq!(seen, "==> Pulling\nlayer 1\n");

    Ok(())
}
