use agent_proto::rpc::{CpuBreakdown, ServerMetricPoint, Temperature};
use app::http::dto::pressure::ServerPressure;
use app::models::{Server, ServerTransport, User};
use laravel::model::create;
use laravel::testing::prelude::*;

async fn server_of(owner: &User, transport: ServerTransport) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: transport,
    })
    .await
}

#[laravel::test]
async fn another_user_cannot_read_pressure(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = server_of(&owner, ServerTransport::Agent).await?;

    app.get(format!("/servers/{}/pressure", server.id))
        .acting_as(&other)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn a_server_without_a_connected_agent_asks_for_one(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;

    for transport in [ServerTransport::Ssh, ServerTransport::Auto] {
        let server = server_of(&owner, transport).await?;
        app.get(format!("/servers/{}/pressure", server.id))
            .acting_as(&owner)
            .await
            .assert_status(409)
            .assert_see("agent_required");
    }

    Ok(())
}

#[test]
fn a_reading_is_shown_in_bytes_with_its_cpu_waits() {
    let temperature = Temperature {
        sensor: "cpu Tctl".into(),
        celsius: 51.0,
    };
    let shown = ServerPressure::from(ServerMetricPoint {
        swap_used_gb: 0.5,
        swap_total_gb: 2.0,
        cpu_breakdown: Some(CpuBreakdown {
            iowait: 7.0,
            steal: 1.5,
            ..Default::default()
        }),
        cpu_per_core: vec![10.0, 90.0],
        temperatures: vec![temperature.clone()],
        ..Default::default()
    });

    assert_eq!((shown.swap_used, shown.swap_total), (500_000_000, 2_000_000_000));
    assert_eq!((shown.iowait, shown.steal), (Some(7.0), Some(1.5)));
    assert_eq!(shown.cores, [10.0, 90.0]);
    assert_eq!(shown.temperatures, [temperature]);
    assert_eq!(ServerPressure::from(ServerMetricPoint::default()).iowait, None);
}
