//! API tokens: full access without scopes, scoped access, expiry, kinds and `/api/v1/me`.

#[path = "support/mcp.rs"]
mod support;

use app::models::{
    ApiToken, Deployment, DeploymentStatus, Schedule, ScheduleScope, TokenKind, TokenScope, User, Workspace,
};
use app::services::log_files::{self, LogKind};
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;
use serde_json::{Value, json};
use support::{deployment, rpc, stack, user};

const TOKEN: &str = "oxo_api-scope-test";

async fn api_token(scopes: Option<&[TokenScope]>) -> laravel::Result<(User, Workspace, ApiToken)> {
    let owner = user("scopes@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let token = create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(team.id),
        name: "ci",
        prefix: &TOKEN[..8],
        token_hash: ApiToken::hash(TOKEN),
        scopes: scopes.map(|scopes| Json(scopes.to_vec())),
    })
    .await?;

    Ok((owner, team, token))
}

async fn get(app: &Application, path: &str) -> TestResponse {
    app.get(path)
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .await
}

async fn post(app: &Application, path: &str) -> TestResponse {
    app.post(path)
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .json(json!({}))
        .await
}

/// A finished deployment with a log, and a schedule with output, in the token's workspace.
async fn records(owner: &User, team: &Workspace) -> laravel::Result<(Deployment, Schedule)> {
    let stack = stack(owner, team, "app").await?;
    let mut deployment = deployment(&stack.service, DeploymentStatus::Failed).await?;
    let path = LogKind::Deployment.path(deployment.id);
    log_files::append(&path, "build-output-line\n").await?;
    update!(deployment { log_path: Some(path) }).await?;
    let mut schedule = create!(Schedule {
        user_id: owner.id,
        workspace_id: Some(team.id),
        scope: ScheduleScope::Panel,
        name: "nightly",
        cron_expression: "0 0 * * *",
        command: "true",
    })
    .await?;
    let path = LogKind::Schedule.path(schedule.id);
    log_files::write(&path, "schedule-output-line").await?;
    update!(schedule { log_path: Some(path) }).await?;

    Ok((deployment, schedule))
}

#[laravel::test]
async fn an_unscoped_api_token_keeps_full_access(app: Application) -> laravel::Result<()> {
    let (owner, team, _) = api_token(None).await?;
    let (deployment, schedule) = records(&owner, &team).await?;

    get(&app, "/api/v1/deployments").await.assert_ok();
    get(&app, &format!("/api/v1/deployments/{}", deployment.id))
        .await
        .assert_ok()
        .assert_see("build-output-line");
    get(&app, &format!("/api/v1/schedules/{}", schedule.id))
        .await
        .assert_ok()
        .assert_see("schedule-output-line");
    // Past the scope check: there is no such record to act on.
    post(&app, "/api/v1/services/999999/deployments")
        .await
        .assert_not_found();
    post(&app, "/api/v1/deployments/999999/cancel").await.assert_not_found();
    post(&app, "/api/v1/schedules/999999/run").await.assert_not_found();
    get(&app, "/api/v1/me")
        .await
        .assert_ok()
        .assert_json_path("scopes", json!(TokenScope::ALL));

    Ok(())
}

#[laravel::test]
async fn a_read_token_cannot_deploy_or_see_logs(app: Application) -> laravel::Result<()> {
    let (owner, team, _) = api_token(Some(&[TokenScope::Read])).await?;
    let (deployment, schedule) = records(&owner, &team).await?;

    get(&app, "/api/v1/deployments").await.assert_ok();
    let shown: Value = get(&app, &format!("/api/v1/deployments/{}", deployment.id))
        .await
        .assert_ok()
        .json();
    assert_eq!(shown["logs"], Value::Null);
    assert_eq!(shown["error"]["message"], "The deployment failed.");
    let run: Value = get(&app, &format!("/api/v1/schedules/{}", schedule.id))
        .await
        .assert_ok()
        .json();
    assert_eq!(run["output"], Value::Null);

    for path in [
        "/api/v1/services/999999/deployments",
        "/api/v1/services/999999/deploy",
        "/api/v1/deployments/999999/cancel",
        "/api/v1/schedules/999999/run",
    ] {
        post(&app, path)
            .await
            .assert_forbidden()
            .assert_json_path("code", "insufficient_scope");
    }

    Ok(())
}

#[laravel::test]
async fn each_scope_opens_only_its_own_routes(app: Application) -> laravel::Result<()> {
    let (owner, team, mut token) = api_token(Some(&[TokenScope::Read])).await?;
    let (deployment, _) = records(&owner, &team).await?;
    let shown = format!("/api/v1/deployments/{}", deployment.id);

    for scope in TokenScope::ALL {
        update!(token {
            scopes: Some(Json(vec![scope])),
        })
        .await?;

        let read = get(&app, "/api/v1/deployments").await;
        if scope == TokenScope::Read {
            read.assert_ok();
        } else {
            read.assert_forbidden();
        }
        let deploy = post(&app, "/api/v1/schedules/999999/run").await;
        if scope == TokenScope::Deploy {
            deploy.assert_not_found();
        } else {
            deploy.assert_forbidden();
        }
        get(&app, "/api/v1/me")
            .await
            .assert_ok()
            .assert_json_path("scopes", json!([scope]));
    }

    update!(token {
        scopes: Some(Json(vec![TokenScope::Read, TokenScope::Logs])),
    })
    .await?;
    get(&app, &shown).await.assert_ok().assert_see("build-output-line");

    Ok(())
}

#[laravel::test]
async fn an_expired_token_is_unauthorized(app: Application) -> laravel::Result<()> {
    let (_, _, mut token) = api_token(None).await?;
    let at: Timestamp = (laravel::now() + 1.hours()).into();
    update!(token { expires_at: Some(at) }).await?;
    get(&app, "/api/v1/me").await.assert_ok();

    let at: Timestamp = (laravel::now() - 1.seconds()).into();
    update!(token { expires_at: Some(at) }).await?;
    get(&app, "/api/v1/me").await.assert_unauthorized();
    get(&app, "/api/v1/deployments").await.assert_unauthorized();

    update!(token {
        kind: TokenKind::Mcp,
        scopes: Some(Json(vec![TokenScope::Read])),
    })
    .await?;
    rpc(&app, TOKEN, "ping", json!({})).await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn api_and_mcp_tokens_stay_on_their_own_surface(app: Application) -> laravel::Result<()> {
    let (_, _, mut token) = api_token(Some(&[TokenScope::Read])).await?;
    rpc(&app, TOKEN, "ping", json!({})).await.assert_unauthorized();

    update!(token { kind: TokenKind::Mcp }).await?;
    rpc(&app, TOKEN, "ping", json!({})).await.assert_ok();
    get(&app, "/api/v1/me").await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn me_describes_the_token_and_version_is_openoxides(app: Application) -> laravel::Result<()> {
    let (owner, team, token) = api_token(Some(&[TokenScope::Read, TokenScope::Deploy])).await?;

    get(&app, "/api/v1/me")
        .await
        .assert_ok()
        .assert_json_path("token.id", token.id)
        .assert_json_path("token.kind", "api")
        .assert_json_missing_path("token.token_hash")
        .assert_json_path("user.id", owner.id)
        .assert_json_path("user.email", "scopes@example.com")
        .assert_json_missing_path("user.password")
        .assert_json_path("workspace.id", team.id)
        .assert_json_path("workspace.name", "Team")
        .assert_json_path("scopes", json!(["read", "deploy"]))
        .assert_json_path("expires_at", json!(null));
    app.get("/api/v1/version")
        .await
        .assert_ok()
        .assert_json_path("version", app::services::update::current_version())
        .assert_json_path("api_version", "v1");

    Ok(())
}

#[laravel::test]
async fn issuing_a_token_checks_its_kind_scopes_and_expiry(app: Application) -> laravel::Result<()> {
    let owner = user("scopes@example.com").await?;
    let issue = |body: Value| {
        app.post("/settings/api-tokens")
            .acting_as(&owner)
            .header("accept", "application/json")
            .json(body)
    };

    issue(json!({ "name": "scoped", "scopes": ["secrets"], "expires_at": "2999-01-01T00:00:00Z" }))
        .await
        .assert_status(201)
        .assert_json_path("record.kind", "api")
        .assert_json_path("record.scopes", json!(["read", "secrets"]));
    issue(json!({ "name": "past", "expires_at": "2000-01-01T00:00:00Z" }))
        .await
        .assert_status(422);
    issue(json!({ "name": "bare", "kind": "mcp" })).await.assert_status(422);
    issue(json!({ "name": "nosy", "kind": "mcp", "scopes": ["secrets"] }))
        .await
        .assert_status(422);
    assert_eq!(ApiToken::query().count().await?, 1);

    Ok(())
}
