//! A script schedule runs as root on its server, so only whoever manages the workspace may touch it.

#[path = "support/api_token.rs"]
mod api_token;

use api_token::bearer;
use app::models::{Schedule, Server, User, Workspace, WorkspaceRole};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn join(workspace: &Workspace, role: WorkspaceRole) -> laravel::Result<User> {
    let mut user = User::factory().create().await?;
    workspace.join(&user, role).await?;
    update!(user {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    Ok(user)
}

#[laravel::test]
async fn a_member_cannot_create_change_run_or_delete_a_server_schedule(app: Application) -> laravel::Result<()> {
    let mut owner = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    update!(owner {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    let member = join(&workspace, WorkspaceRole::Member).await?;
    let admin = join(&workspace, WorkspaceRole::Admin).await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "192.0.2.20",
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;
    let body = json!({ "name": "prune", "cron_expression": "0 3 * * *", "script": "docker system prune -f" });
    let create_url = format!("/servers/{}/schedules", server.id);

    app.post(create_url.as_str())
        .acting_as(&member)
        .json(body.clone())
        .await
        .assert_forbidden();
    assert!(Schedule::query().get().await?.is_empty());
    app.post(create_url.as_str())
        .acting_as(&owner)
        .json(body)
        .await
        .assert_status(302);
    let schedule = Schedule::query().first_or_fail().await?;
    let url = format!("/schedules/{}", schedule.id);

    app.patch(url.as_str())
        .acting_as(&member)
        .json(json!({ "script": "rm -rf /" }))
        .await
        .assert_forbidden();
    app.patch(format!("{url}/enabled"))
        .acting_as(&member)
        .json(json!({ "enabled": false }))
        .await
        .assert_forbidden();
    app.post(format!("{url}/run"))
        .acting_as(&member)
        .await
        .assert_forbidden();
    app.post(format!("/api/v1/schedules/{}/run", schedule.id))
        .header("authorization", bearer(&member).await?)
        .await
        .assert_forbidden();
    app.delete(url.as_str()).acting_as(&member).await.assert_forbidden();

    let untouched = Schedule::find_or_fail(schedule.id).await?;
    assert_eq!(untouched.script.as_deref(), Some("docker system prune -f"));
    assert!(untouched.enabled);
    assert_eq!(untouched.last_status, None);

    app.patch(format!("{url}/enabled"))
        .acting_as(&admin)
        .json(json!({ "enabled": false }))
        .await
        .assert_status(302);
    app.delete(url.as_str()).acting_as(&admin).await.assert_status(302);
    assert!(Schedule::query().get().await?.is_empty());

    Ok(())
}
