//! Servers whose host keeps its own metrics history: read over gRPC, never stored by the panel.

mod support;

use std::sync::Arc;

use agent_grpc::v1::{ContainerHistoryPoint, ServerHistoryPoint};
use app::models::{AgentStatus, ContainerMetric, Resolution, Server, ServerMetric, User};
use app::services::agent::AgentRegistry;
use host_runner::metrics_store::MetricsStore;
use host_runner::service::HostConfig;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::json;
use support::*;

async fn server_of(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "historian",
        host: "192.168.56.31",
        agent_token: Some("s3cret"),
    })
    .await
}

fn now() -> i64 {
    laravel::now().timestamp().as_second()
}

async fn stored_row(server: &Server, age: i64, cpu: f64) -> laravel::Result<()> {
    create!(ServerMetric {
        server_id: server.id,
        resolution: Resolution::OneMinute,
        cpu_percent: cpu,
        mem_used: 1,
        mem_total: 2,
        disk_used: 1,
        disk_total: 2,
        load1: 0.1,
        recorded_at: Timestamp::from_second(now() - age).unwrap(),
    })
    .await?;
    Ok(())
}

async fn wait_for_live_usage(server: &Server) -> laravel::Result<()> {
    let registry = laravel::resolve::<AgentRegistry>().await?;
    eventually("a live sample", || async {
        registry.latest_metrics(server.id).is_some()
    })
    .await;
    Ok(())
}

#[laravel::test]
async fn history_is_read_from_the_host_and_not_stored_by_the_panel(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner).await?;
    // Written before the host kept its own history; the second overlaps it.
    stored_row(&server, 1800, 10.0).await?;
    stored_row(&server, 300, 99.0).await?;

    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(MetricsStore::open(&directory.path().join("metrics.sqlite")).unwrap());
    for (age, cpu) in [(600, 20.0), (540, 30.0)] {
        let point = ServerHistoryPoint {
            timestamp: now() - age,
            cpu_percent: cpu,
            mem_used: 4_000,
            ..Default::default()
        };
        let container = ContainerHistoryPoint {
            timestamp: now() - age,
            cpu_percent: cpu,
            ..Default::default()
        };
        store
            .record(&point, &[("openoxide-svc-7".to_string(), container)])
            .unwrap();
    }
    let token = format!("{}.s3cret", server.id);
    let power = spawn_host_with_history(tunnel_listener().await, token, "historian-1", store);
    wait_until_live(server.id).await;
    wait_for_live_usage(&server).await?;

    app.get(format!("/servers/{}?range=1h", server.id))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("historyAvailable", true)
        .has_count("history", 3)
        .equals("history.0.cpu_percent", 10.0)
        .equals("history.1.cpu_percent", 20.0)
        .equals("history.2.cpu_percent", 30.0)
        .equals("history.2.mem_used", 4_000)
        .has("server.cpu_percent");
    app.get(format!("/servers/{}/container-metrics?range=1h", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("available", true)
        .assert_json_path("containers.0.name", "openoxide-svc-7")
        .assert_json_path("containers.0.service_id", 7)
        .assert_json_path("containers.0.samples.1.cpu", 30.0);

    let rows = ServerMetric::query().filter(ServerMetric::server_id.eq(server.id));
    assert_eq!(rows.count().await?, 2, "the live samples must not become rows");
    assert_eq!(ContainerMetric::query().count().await?, 0);

    drop(power);
    eventually("the host disconnects", || async {
        Server::find(server.id).await.unwrap().unwrap().agent_status == AgentStatus::Disconnected
    })
    .await;
    app.get(format!("/servers/{}?range=7d", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("historyAvailable", false)
        .has_count("history", 0);
    app.get(format!("/servers/{}/container-metrics?range=7d", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("available", false)
        .assert_json_path("containers", json!([]));
    Ok(())
}

#[laravel::test]
async fn an_older_host_still_has_its_samples_stored_by_the_panel(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = server_of(&owner).await?;
    update!(server {
        agent_version: Some("0.0.1")
    })
    .await?;
    let token = format!("{}.s3cret", server.id);
    let _power = spawn_host(tunnel_listener().await, token, "elder-1", HostConfig::default());
    wait_until_live(server.id).await;
    eventually("a stored sample", || async {
        let rows = ServerMetric::query().filter(ServerMetric::server_id.eq(server.id));
        rows.count().await.unwrap() == 1
    })
    .await;

    app.get(format!("/servers/{}?range=1h", server.id))
        .acting_as(&owner)
        .await
        .assert_inertia()
        .equals("historyAvailable", true)
        .has_count("history", 1);
    Ok(())
}
