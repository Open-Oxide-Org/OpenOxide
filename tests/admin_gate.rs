//! Host control and cluster membership take whoever manages the workspace, not any member of it.

use app::models::{AgentCommand, Server, User, Workspace, WorkspaceRole};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

#[laravel::test]
async fn a_member_cannot_run_host_commands_or_change_the_swarm(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut member = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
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
    let base = format!("/servers/{}", server.id);

    for body in [
        json!({ "kind": "docker_stop", "name": "openoxide-traefik" }),
        json!({ "kind": "docker_run", "image": "alpine", "name": "x" }),
        json!({ "kind": "git_clone", "url": "https://example.com/r.git", "dest": "/etc/cron.d" }),
    ] {
        app.post(format!("{base}/agent-commands"))
            .acting_as(&member)
            .json(body)
            .await
            .assert_forbidden();
    }
    app.get(format!("{base}/swarm/join-tokens"))
        .acting_as(&member)
        .await
        .assert_forbidden();
    app.post(format!("{base}/swarm/joins"))
        .acting_as(&member)
        .json(json!({ "manager_server_id": server.id + 1 }))
        .await
        .assert_forbidden();
    app.post(format!("{base}/swarm"))
        .acting_as(&member)
        .json(json!({}))
        .await
        .assert_forbidden();
    app.delete(format!("{base}/swarm"))
        .acting_as(&member)
        .json(json!({}))
        .await
        .assert_forbidden();
    app.patch(format!("{base}/swarm/nodes/abc123"))
        .acting_as(&member)
        .json(json!({ "role": "manager" }))
        .await
        .assert_forbidden();
    app.delete(format!("{base}/swarm/nodes/abc123"))
        .acting_as(&member)
        .json(json!({}))
        .await
        .assert_forbidden();

    assert!(AgentCommand::query().get().await?.is_empty());
    Ok(())
}
