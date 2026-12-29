//! The host journal through a real in-process host, and who may read it.

mod support;

use app::models::{Server, ServerTransport, User};
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use support::{panel_listener, spawn_host, wait_until_live};

async fn server_of(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: ServerTransport::Agent,
    })
    .await
}

#[laravel::test]
async fn logs_are_only_for_those_who_administer_the_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = server_of(&owner).await?;

    for path in ["logs", "log-units"] {
        app.get(format!("/servers/{}/{path}", server.id))
            .acting_as(&other)
            .await
            .assert_forbidden();
    }

    Ok(())
}

#[laravel::test]
async fn a_query_that_cannot_be_read_is_refused_before_the_host_is_asked(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;

    for query in ["source=unit", "source=unit&unit=--all", "after=a%20b"] {
        app.get(format!("/servers/{}/logs?{query}", server.id))
            .acting_as(&owner)
            .await
            .assert_status(422)
            .assert_see("invalid_log_query");
    }

    Ok(())
}

#[laravel::test]
async fn an_offline_agent_only_server_says_why(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;

    app.get(format!("/servers/{}/logs", server.id))
        .acting_as(&owner)
        .await
        .assert_status(502)
        .assert_see("logs_unavailable");

    Ok(())
}

#[laravel::test]
async fn a_live_host_answers_and_follows_from_its_cursor(app: Application) -> laravel::Result<()> {
    if std::process::Command::new("journalctl")
        .arg("--version")
        .output()
        .is_err()
    {
        return Ok(());
    }
    let owner = User::factory().create().await?;
    let mut server = server_of(&owner).await?;
    update!(server {
        transport: ServerTransport::Agent
    })
    .await?;
    let panel = panel_listener().await;
    // No shells allowed: these are the host's typed calls.
    let _host = spawn_host(panel, server.id, "logs-1", HostConfig::default()).await;
    wait_until_live(server.id).await;
    let base = format!("/servers/{}/logs", server.id);

    let first = app
        .get(format!("{base}?lines=5"))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert!(first["entries"].as_array().unwrap().len() <= 5);

    if let Some(cursor) = first["cursor"].as_str() {
        let cursor = cursor.replace('=', "%3D").replace(';', "%3B");
        app.get(format!("{base}?lines=5&range=hour&after={cursor}"))
            .acting_as(&owner)
            .await
            .assert_ok();
    }

    if let Some(oldest) = first["entries"][0]["cursor"].as_str() {
        let newest_first_page = first["entries"][0]["time_us"].as_u64().unwrap();
        let oldest = oldest.replace('=', "%3D").replace(';', "%3B");
        let older = app
            .get(format!("{base}?lines=5&before={oldest}"))
            .acting_as(&owner)
            .await
            .assert_ok()
            .json();
        for entry in older["entries"].as_array().unwrap() {
            assert!(entry["time_us"].as_u64().unwrap() <= newest_first_page);
        }
    }

    let units = app
        .get(format!("/servers/{}/log-units", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .json();
    assert!(units.is_array());

    Ok(())
}
