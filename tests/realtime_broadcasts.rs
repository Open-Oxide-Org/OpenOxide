//! Changes written through the query builder fire no model event, so they publish by hand. These
//! pages stop polling while connected and rely on it.

#[path = "support/mcp.rs"]
mod support;

use app::events::{DashboardInvalidated, PairingChanged};
use app::jobs::setup_server::expire_stale_setups;
use app::models::{Schedule, ScheduleScope, Server, ServerSetup, ServerSetupStatus, User, Workspace, WorkspaceRole};
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};
use support::user;

async fn server(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.9",
    })
    .await
}

fn scoped(records: &[Value], scope: &str) -> usize {
    records.iter().filter(|payload| payload["scope"] == scope).count()
}

#[laravel::test]
async fn an_expired_setup_is_pushed(_app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let server = server(&owner).await?;
    let setup = create!(ServerSetup {
        server_id: server.id,
        user_id: owner.id,
    })
    .await?;
    let long_ago: Timestamp = (laravel::now() - 24.hours()).into();
    update!(ServerSetup::query().filter(ServerSetup::id.eq(setup.id)) { updated_at: long_ago }).await?;
    let broadcasts = laravel::broadcast::fake();

    expire_stale_setups().await?;
    expire_stale_setups().await?;

    broadcasts.assert_broadcasted_times::<DashboardInvalidated>(1);
    let record = &broadcasts.broadcast_named("dashboard.invalidated")[0];
    assert_eq!(record.channels, [format!("private-user.{}", owner.id)]);
    assert_eq!(record.payload["scope"], "servers");
    assert_eq!(record.payload["id"], server.id);
    let setup = ServerSetup::query().find_or_fail(setup.id).await?;
    assert_eq!(setup.status, ServerSetupStatus::Failed);

    Ok(())
}

#[laravel::test]
async fn queueing_and_cancelling_a_schedule_are_pushed(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let server = server(&owner).await?;
    let schedule = create!(Schedule {
        user_id: owner.id,
        server_id: Some(server.id),
        scope: ScheduleScope::Server,
        name: "job",
        cron_expression: "0 0 * * *",
        command: "true",
    })
    .await?;
    let _queue = queue::fake();
    let broadcasts = laravel::broadcast::fake();
    let pushed = || {
        let records: Vec<Value> = broadcasts
            .broadcast_named("dashboard.invalidated")
            .into_iter()
            .map(|record| record.payload)
            .collect();
        scoped(&records, "schedules")
    };

    app.post(format!("/schedules/{}/run", schedule.id))
        .acting_as(&owner)
        .await
        .assert_status(302);
    assert_eq!(pushed(), 1);

    app.post(format!("/schedules/{}/cancellations", schedule.id))
        .acting_as(&owner)
        .await
        .assert_status(302);
    assert_eq!(pushed(), 2);

    Ok(())
}

#[laravel::test]
async fn a_claimed_and_answered_pairing_code_is_pushed_to_its_owner(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let code: Value = app
        .post("/settings/pairing-tokens")
        .acting_as(&owner)
        .json(json!({}))
        .await
        .assert_status(201)
        .json();
    let broadcasts = laravel::broadcast::fake();

    app.post("/api/v1/pairing-tokens/claim")
        .header("accept", "application/json")
        .json(json!({ "code": code["code"], "device_name": "Phone" }))
        .await
        .assert_status(201);
    app.post(format!("/settings/pairing-tokens/{}/deny", code["id"]))
        .acting_as(&owner)
        .header("accept", "application/json")
        .await
        .assert_ok();

    broadcasts.assert_broadcasted_times::<PairingChanged>(2);
    let record = &broadcasts.broadcast_named("pairing.changed")[0];
    assert_eq!(record.channels, [format!("private-user.{}", owner.id)]);
    assert_eq!(record.payload["id"], code["id"]);

    Ok(())
}

#[laravel::test]
async fn pages_learn_whether_the_viewer_is_the_only_member(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let colleague = user("colleague@example.com").await?;

    app.get("/overview")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("auth.workspaces.solo", true);

    let team = Workspace::active(&owner).await?.workspace;
    team.join(&colleague, WorkspaceRole::Member).await?;

    app.get("/overview")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .equals("auth.workspaces.solo", false);

    Ok(())
}
