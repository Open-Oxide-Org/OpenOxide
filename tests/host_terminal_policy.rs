//! A host shell is root on the machine: only whoever manages the server may open one.

use app::models::{Server, User, Workspace, WorkspaceRole};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

async fn join(owner: &User, workspace: &Workspace, role: WorkspaceRole) -> laravel::Result<User> {
    let mut user = User::factory().create().await?;
    assert_ne!(user.id, owner.id);
    workspace.join(&user, role).await?;
    update!(user {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    Ok(user)
}

#[laravel::test]
async fn only_the_owner_and_admins_may_open_a_host_shell(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let outsider = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    let admin = join(&owner, &workspace, WorkspaceRole::Admin).await?;
    let member = join(&owner, &workspace, WorkspaceRole::Member).await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "shell-host",
        host: "203.0.113.9",
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;
    let path = format!("/servers/{}/terminal", server.id);

    for user in [&member, &outsider] {
        app.post(&path).acting_as(user).json(json!({})).await.assert_forbidden();
    }
    // Past the policy; with no agent and no key there is no way onto the host.
    for user in [&owner, &admin] {
        let response = app.post(&path).acting_as(user).json(json!({})).await;
        assert_ne!(response.status(), 403);
    }

    Ok(())
}
