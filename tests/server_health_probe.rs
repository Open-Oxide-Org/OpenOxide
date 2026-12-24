use app::console::queue_server_probes;
use app::events::{AgentStale, ServerReachable};
use app::jobs::probe_server_health::record_probe;
use app::jobs::{CheckAgentHeartbeat, ProbeServerHealth};
use app::models::{
    AgentStatus, Environment, Project, Server, ServerStatus, Service, ServiceKind, ServiceStatus, SshKey, User,
};
use laravel::event;
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::{Dates, ToSpan};

/// Nothing listens on port 1, so the SSH probe is refused at once.
async fn server(owner: &User, status: ServerStatus) -> laravel::Result<Server> {
    let key = create!(SshKey {
        user_id: owner.id,
        name: "probe",
        public_key: "ssh-ed25519 AAAA",
        private_key_encrypted: "key",
    })
    .await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "edge",
        host: "127.0.0.1",
        port: 1,
        ssh_key_id: Some(key.id),
    })
    .await?;
    update!(server { status: status }).await?;
    Ok(server)
}

async fn fresh(server: &Server) -> laravel::Result<Server> {
    Server::query().find_or_fail(server.id).await
}

#[laravel::test]
async fn a_server_goes_offline_only_after_three_failed_probes(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server(&owner, ServerStatus::Online).await?;
    let events = event::fake();

    for failures in 1..=2 {
        app.job(ProbeServerHealth { server_id: server.id })
            .await
            .assert_succeeded();
        let probed = fresh(&server).await?;
        assert_eq!(probed.status, ServerStatus::Online);
        assert_eq!(probed.check_failures, failures);
        assert!(probed.last_checked_at.is_some());
    }
    events.assert_not_dispatched::<AgentStale>();

    for _ in 0..2 {
        app.job(ProbeServerHealth { server_id: server.id })
            .await
            .assert_succeeded();
    }
    assert_eq!(fresh(&server).await?.status, ServerStatus::Offline);
    events.assert_dispatched_times::<AgentStale>(1);
    Ok(())
}

#[laravel::test]
async fn a_successful_probe_brings_a_server_back(_app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = server(&owner, ServerStatus::Offline).await?;
    update!(server { check_failures: 5 }).await?;
    let events = event::fake();

    record_probe(&mut server, Ok(())).await?;
    record_probe(&mut server, Ok(())).await?;

    let recovered = fresh(&server).await?;
    assert_eq!(recovered.status, ServerStatus::Online);
    assert_eq!(recovered.check_failures, 0);
    assert!(recovered.last_checked_at.is_some());
    events.assert_dispatched_times::<ServerReachable>(1);
    Ok(())
}

#[laravel::test]
async fn pending_and_live_agent_servers_are_not_probed(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let pending = server(&owner, ServerStatus::Pending).await?;
    let mut live = server(&owner, ServerStatus::Online).await?;
    update!(live {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;

    for target in [&pending, &live] {
        app.job(ProbeServerHealth { server_id: target.id })
            .await
            .assert_succeeded();
        let untouched = fresh(target).await?;
        assert_eq!(untouched.check_failures, 0);
        assert!(untouched.last_checked_at.is_none());
    }

    let queue = queue::fake();
    queue_server_probes().await?;
    queue.assert_nothing_pushed();
    Ok(())
}

#[laravel::test]
async fn a_stale_heartbeat_queues_a_probe_at_once(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = server(&owner, ServerStatus::Online).await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        agent_connected_at: Some(laravel::now()),
        last_heartbeat_at: Some(laravel::now().minus(10.minutes())),
    })
    .await?;
    let queue = queue::fake();

    app.job(CheckAgentHeartbeat).await.assert_succeeded();

    queue.assert_pushed_where::<ProbeServerHealth>(|job| job.server_id == server.id);
    Ok(())
}

#[laravel::test]
async fn service_pages_report_the_status_of_the_assigned_server(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server(&owner, ServerStatus::Offline).await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "Storefront",
        slug: "storefront",
    })
    .await?;
    create!(Environment {
        project_id: project.id,
        name: "production",
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
    })
    .await?;
    update!(service {
        status: ServiceStatus::Running
    })
    .await?;

    app.get(format!("/projects/{}", project.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("services.0.server_status", "offline")
        .equals("services.0.status", "running");
    app.get(format!("/services/{}", service.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("service.server_status", "offline");
    app.get("/projects")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("projects.0.service_summaries.0.server_status", "offline");
    Ok(())
}
