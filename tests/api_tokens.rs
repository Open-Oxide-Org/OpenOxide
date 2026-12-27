use app::models::{ApiToken, AuditLog, Schedule, ScheduleScope, User, Workspace, WorkspaceMember, WorkspaceRole};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

#[laravel::test]
async fn a_token_is_shown_once_authenticates_the_api_and_stops_working_once_revoked(
    app: Application,
) -> laravel::Result<()> {
    let owner = user("tokens@example.com").await?;
    let other = user("other-tokens@example.com").await?;

    app.post("/settings/api-tokens")
        .acting_as(&owner)
        .json(json!({ "name": "ci" }))
        .await
        .assert_status(201);
    let record = ApiToken::query().first().await?.expect("token should be stored");
    assert_eq!(record.token_hash.len(), 64);

    app.get("/settings/api-tokens")
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_json_path("0.name", "ci")
        .assert_json_path("0.prefix", record.prefix.as_str())
        .assert_json_missing_path("0.token_hash")
        .assert_json_missing_path("0.token");

    // The issued plaintext is only in the creation response, so a known one is stored here.
    let plaintext = "oxo_known-test-token";
    create!(ApiToken {
        user_id: owner.id,
        name: "known",
        prefix: "oxo_known-te",
        token_hash: ApiToken::hash(plaintext),
    })
    .await?;
    let known = ApiToken::query()
        .filter(ApiToken::name.eq("known"))
        .first()
        .await?
        .expect("token");

    app.get("/api/v1/deployments")
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {plaintext}"))
        .await
        .assert_ok();
    assert!(ApiToken::find_or_fail(known.id).await?.last_used_at.is_some());
    app.get("/api/v1/deployments")
        .header("accept", "application/json")
        .header("authorization", "Bearer oxo_wrong")
        .await
        .assert_unauthorized();

    app.delete(format!("/settings/api-tokens/{}", known.id))
        .acting_as(&other)
        .await
        .assert_not_found();
    app.delete(format!("/settings/api-tokens/{}", known.id))
        .acting_as(&owner)
        .await
        .assert_status(204);
    app.get("/api/v1/deployments")
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {plaintext}"))
        .await
        .assert_unauthorized();

    let logs = AuditLog::query().filter(AuditLog::user_id.eq(owner.id)).get().await?;
    assert!(logs.iter().any(|l| l.action == "api_token.created"));
    assert!(logs.iter().any(|l| l.action == "api_token.revoked"));

    Ok(())
}

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Token User",
        email: email,
        password: "password123",
    })
    .await
}

#[laravel::test]
async fn a_token_stays_in_its_workspace_when_the_user_switches(app: Application) -> laravel::Result<()> {
    let owner = user("tokens@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let other = Workspace::open(&owner, "Other", false).await?;
    token(&owner, &team, "oxo_team-token").await?;
    let in_team = schedule(&owner, &team).await?;
    let in_other = schedule(&owner, &other).await?;

    other.switch_to(&owner).await?;

    app.get(format!("/api/v1/schedules/{}", in_team.id))
        .header("authorization", "Bearer oxo_team-token")
        .await
        .assert_ok();
    app.get(format!("/api/v1/schedules/{}", in_other.id))
        .header("authorization", "Bearer oxo_team-token")
        .await
        .assert_not_found();
    let owner = User::find_or_fail(owner.id).await?;
    assert_eq!(owner.active_workspace_id, Some(other.id));

    Ok(())
}

#[laravel::test]
async fn a_token_stops_working_once_its_workspace_is_out_of_reach(app: Application) -> laravel::Result<()> {
    let owner = user("tokens@example.com").await?;
    Workspace::open(&owner, "Home", true).await?;
    let member = user("member@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let membership = create!(WorkspaceMember {
        workspace_id: team.id,
        user_id: member.id,
        role: WorkspaceRole::Member,
    })
    .await?;
    token(&member, &team, "oxo_member-token").await?;
    token(&owner, &team, "oxo_owner-token").await?;

    membership.delete().await?;
    app.get("/api/v1/deployments")
        .header("accept", "application/json")
        .header("authorization", "Bearer oxo_member-token")
        .await
        .assert_unauthorized();

    app.delete(format!("/workspaces/{}", team.id))
        .acting_as(&owner)
        .await
        .assert_redirect_to("/overview");
    app.get("/api/v1/deployments")
        .header("accept", "application/json")
        .header("authorization", "Bearer oxo_owner-token")
        .await
        .assert_unauthorized();

    Ok(())
}

async fn schedule(owner: &User, workspace: &Workspace) -> laravel::Result<Schedule> {
    create!(Schedule {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        scope: ScheduleScope::Panel,
        name: "nightly",
        cron_expression: "0 0 * * *",
        command: "true",
    })
    .await
}

async fn token(owner: &User, workspace: &Workspace, plaintext: &str) -> laravel::Result<ApiToken> {
    create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "ci",
        prefix: &plaintext[..8],
        token_hash: ApiToken::hash(plaintext),
    })
    .await
}

#[laravel::test]
async fn scopes_make_an_mcp_token_and_always_include_read(app: Application) -> laravel::Result<()> {
    let owner = user("tokens@example.com").await?;

    app.post("/settings/api-tokens")
        .acting_as(&owner)
        .json(json!({ "name": "agent", "kind": "mcp", "scopes": ["deploy", "logs", "deploy"] }))
        .await
        .assert_status(201)
        .assert_json_path("record.scopes", json!(["read", "logs", "deploy"]));
    app.post("/settings/api-tokens")
        .acting_as(&owner)
        .header("accept", "application/json")
        .json(json!({ "name": "none", "kind": "mcp", "scopes": [] }))
        .await
        .assert_status(422);
    app.post("/settings/api-tokens")
        .acting_as(&owner)
        .header("accept", "application/json")
        .json(json!({ "name": "bogus", "scopes": ["root"] }))
        .await
        .assert_status(422);
    app.post("/settings/api-tokens")
        .acting_as(&owner)
        .json(json!({ "name": "rest" }))
        .await
        .assert_status(201)
        .assert_json_path("record.scopes", json!(null));

    let logs = AuditLog::query().filter(AuditLog::user_id.eq(owner.id)).get().await?;
    assert!(
        logs.iter()
            .any(|log| log.metadata.as_deref() == Some("MCP scopes: read, logs, deploy"))
    );

    Ok(())
}
