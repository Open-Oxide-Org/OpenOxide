//! Database metrics are kept by the host and only relayed by the panel.

mod support;

use std::sync::Arc;

use agent_grpc::v1::{DatabaseHistoryPoint, DbMetricsStatus, DbStudioEngine, ServerHistoryPoint};
use app::models::{Project, Server, Service, ServiceKind, User};
use host_runner::metrics_store::{DatabaseSample, MetricsStore};
use host_runner::service::HostConfig;
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::*;

async fn database_of(owner: &User) -> laravel::Result<(Server, Service)> {
    let server = create!(Server {
        user_id: owner.id,
        name: "databases",
        host: "192.168.56.41",
        agent_token: Some("s3cret"),
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "data",
        slug: "data",
        description: None::<String>,
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "cache",
        kind: ServiceKind::Database,
        db_kind: Some("redis"),
    })
    .await?;
    Ok((server, service))
}

fn sample(name: String, timestamp: i64) -> DatabaseSample {
    DatabaseSample {
        name,
        engine: DbStudioEngine::Redis,
        status: DbMetricsStatus::Ok,
        point: Some(DatabaseHistoryPoint {
            timestamp,
            connections: Some(2.0),
            ops_rate: Some(1.5),
            size_bytes: Some(2048),
            ..Default::default()
        }),
    }
}

#[laravel::test]
async fn a_service_sees_the_samples_of_its_own_containers(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, service) = database_of(&owner).await?;

    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(MetricsStore::open(&directory.path().join("metrics.sqlite")).unwrap());
    let at = laravel::now().timestamp().as_second() - 60;
    let own = format!("openoxide-svc-{}", service.id);
    let other = format!("openoxide-svc-{}", service.id + 1);
    let point = ServerHistoryPoint {
        timestamp: at,
        ..Default::default()
    };
    store
        .record_all(&point, &[], &[sample(own.clone(), at), sample(other, at)])
        .unwrap();
    let token = format!("{}.s3cret", server.id);
    let _power = spawn_host_with_history(tunnel_listener().await, token, "databases-1", store);
    wait_until_live(server.id).await;

    let body: Value = app
        .get(format!("/services/{}/database-metrics?range=1h", service.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("available", true)
        .assert_json_path("supported", true)
        .assert_json_path("containers.0.name", own.as_str())
        .assert_json_path("containers.0.engine", "redis")
        .assert_json_path("containers.0.status", "ok")
        .assert_json_path("containers.0.samples.0.ops_rate", 1.5)
        .assert_json_path("containers.0.samples.0.hit_ratio", json!(null))
        .json();
    assert_eq!(body["containers"].as_array().map(Vec::len), Some(1));

    // Another service's container is not reachable through this one.
    app.get(format!(
        "/services/{}/database-queries?container=openoxide-svc-{}",
        service.id,
        service.id + 1
    ))
    .acting_as(&owner)
    .await
    .assert_not_found();

    let stranger = User::factory().create().await?;
    for path in ["database-metrics", "database-queries?container=openoxide-svc-1"] {
        app.get(format!("/services/{}/{path}", service.id))
            .acting_as(&stranger)
            .await
            .assert_forbidden();
    }
    Ok(())
}

#[laravel::test]
async fn a_host_without_database_metrics_is_reported_and_never_an_error(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let (server, service) = database_of(&owner).await?;
    let token = format!("{}.s3cret", server.id);
    // No metrics store: what an older agent answers.
    let _power = spawn_host(tunnel_listener().await, token, "elder-1", HostConfig::default());
    wait_until_live(server.id).await;

    app.get(format!("/services/{}/database-metrics", service.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("supported", false)
        .assert_json_path("containers", json!([]));
    Ok(())
}
