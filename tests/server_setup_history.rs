use app::jobs::setup_server::save_output;
use app::models::{Server, ServerSetup, ServerSetupStatus, User};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;

async fn server_of(owner: &User, name: &str) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: name,
        host: "203.0.113.20",
    })
    .await
}

async fn finished_run(server: &Server, status: ServerSetupStatus, log: &str) -> laravel::Result<ServerSetup> {
    let mut setup = create!(ServerSetup {
        server_id: server.id,
        user_id: server.user_id,
        status: ServerSetupStatus::Running,
    })
    .await?;
    save_output(&mut setup, log).await?;
    update!(setup {
        status: status,
        message: Some("Done."),
        finished_at: Some(laravel::now()),
    })
    .await?;
    Ok(setup)
}

#[laravel::test]
async fn the_server_list_summarizes_each_servers_latest_setup(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner, "vps").await?;
    finished_run(&server, ServerSetupStatus::Failed, "first\n").await?;
    let latest = finished_run(&server, ServerSetupStatus::Succeeded, "second\n").await?;
    server_of(&owner, "fresh").await?;

    let page = app.get("/servers").acting_as(&owner).await;
    let page = page.assert_inertia();
    // Newest first: the fresh server, then the one with runs.
    page.equals("servers.1.name", "fresh".to_string())
        .equals("servers.2.name", "vps".to_string())
        .equals("servers.2.latest_setup.id", latest.id)
        .equals("servers.2.latest_setup.status", "succeeded".to_string())
        .missing("servers.1.latest_setup")
        .missing("servers.2.latest_setup.log_path");

    Ok(())
}

#[laravel::test]
async fn past_runs_and_their_logs_can_be_read_after_they_finished(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner, "vps").await?;
    let first = finished_run(&server, ServerSetupStatus::Failed, "==> first attempt\n").await?;
    let second = finished_run(&server, ServerSetupStatus::Succeeded, "==> second attempt\n").await?;
    let queue = queue::fake();

    app.get(format!("/servers/{}/setups", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("0.id", second.id)
        .assert_json_path("0.status", "succeeded")
        .assert_json_path("1.id", first.id)
        .assert_json_path("1.status", "failed");

    app.get(format!("/servers/{}/setup/stream", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_see("second attempt")
        .assert_dont_see("first attempt");

    app.get(format!("/servers/{}/setup/stream?setup={}", server.id, first.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_see("first attempt")
        .assert_dont_see("second attempt");

    queue.assert_nothing_pushed();
    Ok(())
}

#[laravel::test]
async fn a_run_of_another_server_is_not_replayed(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner, "vps").await?;
    let other = server_of(&owner, "other").await?;
    let foreign = finished_run(&other, ServerSetupStatus::Succeeded, "==> other host\n").await?;

    app.get(format!("/servers/{}/setup/stream?setup={}", server.id, foreign.id))
        .acting_as(&owner)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn another_workspace_cannot_read_setup_runs_or_logs(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let outsider = User::factory().create().await?;
    app.get("/servers").acting_as(&owner).await.assert_ok();
    app.get("/servers").acting_as(&outsider).await.assert_ok();
    let server = server_of(&owner, "vps").await?;
    let run = finished_run(&server, ServerSetupStatus::Succeeded, "==> private output\n").await?;

    app.get(format!("/servers/{}/setups", server.id))
        .acting_as(&outsider)
        .await
        .assert_forbidden();
    for path in [
        format!("/servers/{}/setup/stream", server.id),
        format!("/servers/{}/setup/stream?setup={}", server.id, run.id),
    ] {
        app.get(path)
            .acting_as(&outsider)
            .await
            .assert_forbidden()
            .assert_dont_see("private output");
    }

    Ok(())
}
