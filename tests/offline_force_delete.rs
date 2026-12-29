//! Deleting services and projects whose server cannot be reached: refused unless forced.

#[path = "support/api_token.rs"]
mod api_token;
#[path = "support/mesh_host.rs"]
mod mesh_host;

use api_token::bearer;
use app::events::AuditRecorded;
use app::models::{
    Deployment, DeploymentStatus, Project, Server, ServerStatus, ServerTransport, Service, ServiceKind, ServiceStatus,
    User, Workspace,
};
use laravel::event::{self, EventFake};
use laravel::http::StatusCode;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use mesh_host::{Host, live_server};

async fn owner() -> laravel::Result<User> {
    let mut owner = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    update!(owner {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    Ok(owner)
}

/// No key and no agent: nothing can reach it.
async fn offline_server(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        workspace_id: owner.active_workspace_id,
        name: "gone-1",
        host: "203.0.113.9",
        status: ServerStatus::Offline,
        transport: ServerTransport::Ssh,
    })
    .await
}

async fn project_of(owner: &User) -> laravel::Result<Project> {
    create!(Project {
        user_id: owner.id,
        workspace_id: owner.active_workspace_id,
        name: "Storefront",
        slug: "storefront",
    })
    .await
}

async fn service_on(project: &Project, server: &Server, name: &str) -> laravel::Result<Service> {
    create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: name,
        kind: ServiceKind::App,
        branch: "main",
        status: ServiceStatus::Running,
    })
    .await
}

fn audited(events: &EventFake, action: &'static str) {
    events.assert_dispatched_where(|event: &AuditRecorded| {
        event.action == action
            && event
                .metadata
                .as_deref()
                .is_some_and(|meta| meta.contains(r#""forced":true"#) && meta.contains("skipped_host_cleanup"))
    });
}

#[laravel::test]
async fn an_ordinary_delete_keeps_the_service_and_offers_to_force(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&project, &server, "web").await?;

    app.delete(format!("/services/{}", service.id))
        .acting_as(&owner)
        .await
        .assert_redirect()
        .assert_session_present("unreachable_delete");
    app.delete(format!("/projects/{}", project.id))
        .acting_as(&owner)
        .await
        .assert_redirect()
        .assert_session_present("unreachable_delete");

    assert!(Service::find(service.id).await?.is_some());
    assert!(Project::find(project.id).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn a_forced_delete_removes_the_record_and_says_what_was_left(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&project, &server, "web").await?;
    let events = event::fake();

    app.delete(format!("/services/{}?force=true", service.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to(format!("/projects/{}", project.id))
        .assert_session_missing("unreachable_delete");

    assert!(Service::find(service.id).await?.is_none());
    audited(&events, "service.deleted");
    Ok(())
}

#[laravel::test]
async fn a_forced_project_delete_removes_every_record(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = offline_server(&owner).await?;
    service_on(&project, &server, "web").await?;
    service_on(&project, &server, "worker").await?;
    let events = event::fake();

    app.delete(format!("/projects/{}?force=true", project.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/projects");

    assert!(Project::find(project.id).await?.is_none());
    assert_eq!(Service::query().count().await?, 0);
    audited(&events, "project.deleted");
    Ok(())
}

#[laravel::test]
async fn forcing_still_waits_for_an_active_deployment(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&project, &server, "web").await?;
    create!(Deployment {
        service_id: service.id,
        status: DeploymentStatus::Running,
    })
    .await?;

    app.delete(format!("/services/{}?force=true", service.id))
        .acting_as(&owner)
        .await
        .assert_redirect()
        .assert_session_missing("unreachable_delete");
    app.delete(format!("/projects/{}?force=true", project.id))
        .acting_as(&owner)
        .await
        .assert_redirect();

    assert!(Service::find(service.id).await?.is_some());
    assert!(Project::find(project.id).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn another_user_cannot_force_delete(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&project, &server, "web").await?;
    let other = User::factory().create().await?;

    app.delete(format!("/services/{}?force=true", service.id))
        .acting_as(&other)
        .await
        .assert_forbidden();
    app.delete(format!("/projects/{}?force=true", project.id))
        .acting_as(&other)
        .await
        .assert_forbidden();

    assert!(Service::find(service.id).await?.is_some());
    Ok(())
}

#[laravel::test]
async fn forcing_a_reachable_server_still_cleans_it(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = live_server(&owner, "up", "10.0.0.5").await?;
    let service = service_on(&project, &server, "web").await?;
    let host = Host::default();

    host.serve(async {
        app.delete(format!("/services/{}?force=true", service.id))
            .acting_as(&owner)
            .await
            .assert_redirect_to(format!("/projects/{}", project.id));
    })
    .await;

    assert!(Service::find(service.id).await?.is_none());
    assert!(!host.scripts(server.id).is_empty());
    Ok(())
}

#[laravel::test]
async fn the_api_refuses_until_forced(app: Application) -> laravel::Result<()> {
    let owner = owner().await?;
    let project = project_of(&owner).await?;
    let server = offline_server(&owner).await?;
    let service = service_on(&project, &server, "web").await?;
    let token = bearer(&owner).await?;

    app.delete(format!("/api/v1/services/{}", service.id))
        .header("authorization", token.clone())
        .await
        .assert_status(StatusCode::CONFLICT)
        .assert_see("host_unreachable");
    app.delete(format!("/api/v1/projects/{}?cascade=true&force=true", project.id))
        .header("authorization", token.clone())
        .await
        .assert_ok()
        .assert_see("warnings");

    assert!(Project::find(project.id).await?.is_none());
    Ok(())
}
