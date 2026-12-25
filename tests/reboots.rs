//! Rebooting against a stand-in host; nothing here touches this machine.

#[path = "support/package_host.rs"]
mod package_host;

use app::actions::server_leases;
use app::models::{AuditLog, Server};
use laravel::testing::prelude::*;
use package_host::{UBUNTU, live_server, on_host, sent, shared_server};
use serde_json::json;

async fn is_leased(server: &Server) -> laravel::Result<bool> {
    Ok(server_leases::is_held(&Server::query().find_or_fail(server.id).await?))
}

async fn actions() -> laravel::Result<Vec<String>> {
    Ok(AuditLog::query()
        .get()
        .await?
        .into_iter()
        .map(|log| log.action)
        .filter(|action| action.starts_with("server.reboot"))
        .collect())
}

#[laravel::test]
async fn members_may_not_reboot(app: Application) -> laravel::Result<()> {
    let (_, member, server) = shared_server().await?;
    let url = format!("/servers/{}/reboot", server.id);

    app.post(&url)
        .acting_as(&member)
        .json(json!({ "confirm": "edge-1" }))
        .await
        .assert_forbidden();
    app.delete(&url).acting_as(&member).await.assert_forbidden();
    Ok(())
}

#[laravel::test]
async fn a_reboot_needs_the_name_and_a_free_server(app: Application) -> laravel::Result<()> {
    let owner = app::models::User::factory().create().await?;
    let server = live_server(&owner).await?;
    let url = format!("/servers/{}/reboot", server.id);

    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "confirm": "edge-2" }))
        .await
        .assert_status(422);
    server_leases::claim(server.id, "package-run-1", 60).await?;
    app.post(&url)
        .acting_as(&owner)
        .json(json!({ "confirm": "edge-1" }))
        .await
        .assert_status(409);
    assert!(app::models::AgentCommand::query().first().await?.is_none());
    Ok(())
}

#[laravel::test]
async fn a_reboot_is_delayed_recorded_and_can_be_cancelled(app: Application) -> laravel::Result<()> {
    let owner = app::models::User::factory().create().await?;
    let server = live_server(&owner).await?;
    let url = format!("/servers/{}/reboot", server.id);

    let (response, scripts) = on_host(&server, UBUNTU, async {
        app.post(&url)
            .acting_as(&owner)
            .json(json!({ "confirm": "edge-1" }))
            .await
    })
    .await;
    response.assert_status(202).assert_see("boot-1");
    assert_eq!(sent(&scripts, "shutdown -r +1").len(), 1);
    assert!(is_leased(&server).await?, "nothing else starts before it goes down");

    let (response, scripts) = on_host(&server, UBUNTU, async { app.delete(&url).acting_as(&owner).await }).await;
    response.assert_status(204);
    assert_eq!(sent(&scripts, "shutdown -c").len(), 1);
    assert!(!is_leased(&server).await?);
    assert_eq!(actions().await?, ["server.reboot_requested", "server.reboot_cancelled"]);
    Ok(())
}
