use app::events::ClusterSnapshot;
use app::models::{InAppNotification, NotificationChannel, Server, SwarmSnapshot, User};
use app::services::notifications::NotificationChannelConfig;
use app::services::swarm::alerts::{Quorum, QuorumAlert, check, even_manager_advice, quorum_of};
use app::services::swarm::{SwarmNode, SwarmOverview, SwarmStatus, quorum_message};
use laravel::http::client;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::docker::core::types::{NodeAvailability, NodeRole};

fn manager(reachability: &str) -> SwarmNode {
    SwarmNode {
        id: "node".to_string(),
        hostname: "node".to_string(),
        role: NodeRole::Manager,
        availability: NodeAvailability::Active,
        status: Default::default(),
        addr: "10.0.0.1".to_string(),
        leader: false,
        reachability: Some(reachability.to_string()),
        engine_version: "29.0".to_string(),
        labels: Default::default(),
        current: false,
        server_status: None,
    }
}

fn overview(reachability: &[&str], nodes_error: Option<String>) -> SwarmOverview {
    SwarmOverview {
        status: SwarmStatus {
            state: "active".to_string(),
            active: true,
            ..Default::default()
        },
        nodes: reachability.iter().map(|state| manager(state)).collect(),
        nodes_error,
        control_server_id: None,
        read_at: None,
        workloads: Default::default(),
    }
}

fn read(overview: SwarmOverview, error: Option<&str>) -> ClusterSnapshot {
    ClusterSnapshot {
        server_id: 1,
        overview: Some(overview),
        error: error.map(str::to_string),
        synced_at: None,
        manager_reachable: true,
    }
}

async fn member(user: &User, name: &str, host: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: user.id,
        name: name,
        host: host,
    })
    .await?;
    update!(server {
        swarm_state: Some("active"),
        swarm_role: Some("manager"),
        swarm_cluster_id: Some("cluster-a"),
    })
    .await?;
    create!(SwarmSnapshot { server_id: server.id }).await?;

    Ok(server)
}

async fn store(server: &Server, overview: SwarmOverview) -> laravel::Result<()> {
    let state = serde_json::to_string(&overview)?;
    update!(SwarmSnapshot::query().filter(SwarmSnapshot::server_id.eq(server.id)) {
        state: Some(state.as_str()),
    })
    .await?;

    Ok(())
}

async fn inbox(user: &User) -> laravel::Result<Vec<InAppNotification>> {
    InAppNotification::query()
        .filter(InAppNotification::user_id.eq(user.id))
        .order_by(InAppNotification::id.asc())
        .get()
        .await
}

#[test]
fn quorum_needs_more_than_half_of_the_managers() {
    let healthy = |states: &[&str]| quorum_of(&read(overview(states, None), None)) == Quorum::Healthy;

    assert!(healthy(&["reachable"]));
    assert!(healthy(&["reachable", "reachable", "unreachable"]));
    assert!(healthy(&["reachable", "unknown", "unreachable"]));
    assert!(!healthy(&["reachable", "unreachable"]));
    assert!(!healthy(&["reachable", "unreachable", "unreachable"]));
}

#[test]
fn a_refused_manager_read_is_quorum_loss_but_a_failed_host_read_is_not() {
    let refused = overview(&[], Some(quorum_message(1, 3)));
    assert!(matches!(quorum_of(&read(refused.clone(), None)), Quorum::Lost { .. }));

    assert_eq!(quorum_of(&read(refused, Some("connection refused"))), Quorum::Unknown);
    let other = overview(&[], Some("permission denied".to_string()));
    assert_eq!(quorum_of(&read(other, None)), Quorum::Unknown);
}

#[test]
fn only_even_manager_counts_get_advice() {
    for odd_or_none in [0, 1, 3, 5] {
        assert_eq!(even_manager_advice(odd_or_none), None);
    }
    assert_eq!(
        even_manager_advice(2).as_deref(),
        Some(
            "2 managers can tolerate 0 manager failures; use an odd number (1, 3, or 5) of managers for quorum resilience."
        )
    );
    assert!(
        even_manager_advice(4).is_some_and(|advice| advice.starts_with("4 managers can tolerate 1 manager failure;"))
    );
}

#[laravel::test]
async fn quorum_loss_alerts_the_channels_once_per_cluster_and_again_on_recovery(
    _app: Application,
) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let config: NotificationChannelConfig =
        serde_json::from_value(serde_json::json!({ "webhook_url": "https://discord.test/hook" }))?;
    create!(NotificationChannel {
        user_id: user.id,
        name: "ops",
        kind: "discord",
        summary: "Discord",
        config_encrypted: &config,
    })
    .await?;
    let first = member(&user, "manager-1", "10.0.0.1").await?;
    let second = member(&user, "manager-2", "10.0.0.2").await?;
    let http = client::fake();

    store(&first, overview(&["reachable", "reachable"], None)).await?;
    assert_eq!(check(first.id).await?, QuorumAlert::Quiet);
    http.assert_sent_count(0);

    let lost = overview(&["reachable", "unreachable"], None);
    store(&first, lost.clone()).await?;
    store(&second, lost).await?;
    assert_eq!(check(first.id).await?, QuorumAlert::Raised);
    assert_eq!(check(first.id).await?, QuorumAlert::Quiet);
    assert_eq!(check(second.id).await?, QuorumAlert::Quiet);
    http.assert_sent_count(1);

    let raised = inbox(&user).await?;
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0].title, "Swarm cluster of manager-1 lost quorum");
    assert!(raised[0].body.contains("1 of 2 managers reachable"));
    assert!(raised[0].body.contains("use an odd number"));

    store(&second, overview(&["reachable", "reachable"], None)).await?;
    assert_eq!(check(second.id).await?, QuorumAlert::Restored);
    assert_eq!(check(second.id).await?, QuorumAlert::Quiet);
    http.assert_sent_count(2);
    assert_eq!(inbox(&user).await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn a_read_that_says_nothing_leaves_the_alert_open(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let server = member(&user, "manager-1", "10.0.0.1").await?;

    store(&server, overview(&[], Some(quorum_message(1, 3)))).await?;
    assert_eq!(check(server.id).await?, QuorumAlert::Raised);

    store(&server, overview(&[], Some("permission denied".to_string()))).await?;
    assert_eq!(check(server.id).await?, QuorumAlert::Quiet);

    store(&server, overview(&["reachable"], None)).await?;
    assert_eq!(check(server.id).await?, QuorumAlert::Restored);

    Ok(())
}
