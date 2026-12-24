use app::models::{
    Deployment, DeploymentStatus, Environment, Project, Server, ServerTransport, Service, ServiceStatus, User,
    Workspace,
};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

async fn fresh(user: &User) -> laravel::Result<User> {
    Ok(User::find(user.id).await?.expect("user"))
}

async fn deployed_service(owner: &User) -> laravel::Result<()> {
    let workspace = Workspace::active(owner).await?;
    let project = create!(Project {
        user_id: owner.id,
        workspace_id: Some(workspace.id()),
        name: "Storefront",
        slug: "storefront",
    })
    .await?;
    create!(Environment {
        project_id: project.id,
        name: "production",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        name: "web",
        status: ServiceStatus::Failed,
    })
    .await?;
    for status in [DeploymentStatus::Succeeded, DeploymentStatus::Failed] {
        create!(Deployment {
            service_id: service.id,
            status: status,
        })
        .await?;
    }

    Ok(())
}

#[laravel::test]
async fn overview_requires_a_signed_in_user(app: Application) -> laravel::Result<()> {
    app.get("/overview").await.assert_redirect_to("/login");

    Ok(())
}

#[laravel::test]
async fn overview_summarises_the_active_workspace_only(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    deployed_service(&owner).await?;

    app.get("/overview")
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_ok()
        .assert_inertia()
        .component("Overview")
        .has_count("projects", 1)
        .equals("projects.0.name", "Storefront")
        .equals("environmentCount", 1)
        .has_count("services", 1)
        .equals("services.0.name", "web")
        .equals("services.0.status", "failed")
        .has_count("deployments", 2)
        .has_count("history", 0)
        .equals("deployments.0.service.name", "web")
        .has_count("activity.all", 2)
        .has_count("activity.succeeded", 1)
        .has_count("activity.failed", 1);

    app.post("/workspaces")
        .acting_as(&fresh(&owner).await?)
        .json(json!({ "name": "Client Co" }))
        .await;

    app.get("/overview")
        .acting_as(&fresh(&owner).await?)
        .await
        .assert_inertia()
        .has_count("projects", 0)
        .equals("environmentCount", 0)
        .has_count("services", 0)
        .has_count("deployments", 0)
        .has_count("activity.all", 0);

    Ok(())
}

#[laravel::test]
async fn overview_never_charts_a_server_outside_the_workspace(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let stranger = User::factory().create().await?;
    let theirs = create!(Server {
        user_id: stranger.id,
        name: "theirs",
        host: "203.0.113.7",
    })
    .await?;
    let ours = create!(Server {
        user_id: owner.id,
        name: "ours",
        host: "203.0.113.8",
        transport: ServerTransport::Ssh,
    })
    .await?;

    app.get(format!("/overview?server={}", theirs.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("selectedServer", ours.id)
        .has_count("servers", 1);

    Ok(())
}
