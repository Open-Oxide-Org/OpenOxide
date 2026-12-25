use app::models::{AgentStatus, Server, ServerStatus, User};
use app::services::update::current_version;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

#[laravel::test]
async fn the_server_list_shows_agent_state_and_never_the_token(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "edge-node",
        host: "10.0.0.2",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        agent_version: Some("9.8.7"),
        agent_token: Some("very-secret-token"),
    })
    .await?;

    app.command("server:list")
        .await
        .assert_successful()
        .assert_output_contains("edge-node")
        .assert_output_contains("10.0.0.2")
        .assert_output_contains("connected")
        .assert_output_contains("9.8.7")
        .assert_output_contains("never")
        .assert_output_missing("very-secret-token");
    Ok(())
}

#[laravel::test]
async fn version_prints_the_installed_release(app: Application) -> laravel::Result<()> {
    let result = app.command("version").await;
    result.assert_successful();
    assert_eq!(result.output().trim(), current_version());
    Ok(())
}

#[laravel::test]
async fn status_reports_a_healthy_panel(app: Application) -> laravel::Result<()> {
    User::reserve_owner().await?;
    let user = User::factory().create().await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "up",
        host: "10.0.0.3",
    })
    .await?;
    update!(server {
        status: ServerStatus::Online
    })
    .await?;

    app.command("status")
        .await
        .assert_successful()
        .assert_output_contains(&format!("Release:  {}", current_version()))
        .assert_output_contains("Database: reachable")
        .assert_output_contains("Users:    1")
        .assert_output_contains("Servers:  1/1 online");
    Ok(())
}
