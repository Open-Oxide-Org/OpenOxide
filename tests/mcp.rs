//! `/mcp`: who may connect, and both protocol revisions.

#[path = "support/mcp.rs"]
mod support;

use app::models::{ApiToken, TokenScope, Workspace, WorkspaceMember, WorkspaceRole};
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{ALL, rpc, token, user};

const TOKEN: &str = "oxo_mcp-test-token";
const MODERN: &str = "2026-07-28";

async fn connected(scopes: &[TokenScope]) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    token(&owner, &team, TOKEN, scopes).await?;
    Ok(())
}

async fn modern(app: &Application, method: &str, name: Option<&str>, mut params: Value) -> TestResponse {
    params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": MODERN });
    let mut request = app
        .post("/mcp")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("mcp-protocol-version", MODERN)
        .header("mcp-method", method);
    if let Some(name) = name {
        request = request.header("mcp-name", name);
    }
    request
        .json(json!({ "jsonrpc": "2.0", "id": "a", "method": method, "params": params }))
        .await
}

#[laravel::test]
async fn only_a_live_scoped_token_of_a_workspace_connects(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let scoped = token(&owner, &team, TOKEN, &[TokenScope::Read]).await?;
    create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(team.id),
        name: "rest",
        prefix: "oxo_rest",
        token_hash: ApiToken::hash("oxo_rest-token"),
    })
    .await?;
    create!(ApiToken {
        user_id: owner.id,
        name: "homeless",
        prefix: "oxo_home",
        token_hash: ApiToken::hash("oxo_homeless-token"),
        scopes: Some(laravel::db::Json(vec![TokenScope::Read])),
    })
    .await?;

    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    app.post("/mcp")
        .json(ping.clone())
        .await
        .assert_unauthorized()
        .assert_header("www-authenticate", "Bearer");
    for wrong in ["oxo_wrong", "oxo_rest-token", "oxo_homeless-token"] {
        rpc(&app, wrong, "ping", json!({}))
            .await
            .assert_unauthorized()
            .assert_header("www-authenticate", "Bearer");
    }
    rpc(&app, TOKEN, "ping", json!({})).await.assert_ok();

    scoped.delete().await?;
    rpc(&app, TOKEN, "ping", json!({})).await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn an_mcp_token_cannot_use_the_rest_api(app: Application) -> laravel::Result<()> {
    connected(&ALL).await?;

    app.get("/api/v1/deployments")
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .await
        .assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn leaving_the_workspace_ends_the_token(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    let member = user("member@example.com").await?;
    let team = Workspace::open(&owner, "Team", false).await?;
    let membership = create!(WorkspaceMember {
        workspace_id: team.id,
        user_id: member.id,
        role: WorkspaceRole::Member,
    })
    .await?;
    token(&member, &team, TOKEN, &[TokenScope::Read]).await?;

    rpc(&app, TOKEN, "ping", json!({})).await.assert_ok();
    membership.delete().await?;
    rpc(&app, TOKEN, "ping", json!({})).await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn browsers_and_other_verbs_are_turned_away(app: Application) -> laravel::Result<()> {
    connected(&ALL).await?;

    // Matching `Host` is what a DNS rebinding attack looks like.
    for origin in ["http://localhost", "https://evil.example", "null"] {
        app.post("/mcp")
            .header("authorization", format!("Bearer {TOKEN}"))
            .header("host", "localhost")
            .header("origin", origin)
            .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
            .await
            .assert_status(403);
    }
    app.get("/mcp").await.assert_status(405).assert_header("allow", "POST");
    app.delete("/mcp").await.assert_status(405);

    Ok(())
}

#[laravel::test]
async fn a_legacy_client_initializes_lists_and_calls(app: Application) -> laravel::Result<()> {
    connected(&[TokenScope::Read]).await?;

    rpc(&app, TOKEN, "initialize", json!({ "protocolVersion": "2025-06-18" }))
        .await
        .assert_ok()
        .assert_json_path("result.protocolVersion", "2025-06-18")
        .assert_json_path("result.serverInfo.name", "openoxide");
    rpc(&app, TOKEN, "initialize", json!({ "protocolVersion": "1999-01-01" }))
        .await
        .assert_json_path("result.protocolVersion", "2025-11-25");
    app.post("/mcp")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("mcp-protocol-version", "2025-06-18")
        .json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .await
        .assert_status(202);
    let listed = rpc(&app, TOKEN, "tools/list", json!({})).await.assert_ok().json();
    assert_eq!(listed["result"]["tools"].as_array().map(Vec::len), Some(11));
    assert!(listed["result"].get("resultType").is_none());
    rpc(&app, TOKEN, "tools/call", json!({ "name": "list_servers" }))
        .await
        .assert_ok()
        .assert_json_path("result.isError", false);

    app.post("/mcp")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("mcp-protocol-version", "2024-01-01")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .await
        .assert_status(400)
        .assert_json_path("error.code", -32022);

    Ok(())
}

#[laravel::test]
async fn a_modern_client_discovers_lists_and_calls(app: Application) -> laravel::Result<()> {
    connected(&ALL).await?;

    modern(&app, "server/discover", None, json!({}))
        .await
        .assert_ok()
        .assert_json_path("result.resultType", "complete")
        .assert_json_path("result.supportedVersions.0", MODERN)
        .assert_json_path("id", "a");
    let listed = modern(&app, "tools/list", None, json!({})).await.assert_ok().json();
    assert_eq!(listed["result"]["tools"].as_array().map(Vec::len), Some(25));
    for name in ["list_servers", "=?base64?bGlzdF9zZXJ2ZXJz?="] {
        modern(&app, "tools/call", Some(name), json!({ "name": "list_servers" }))
            .await
            .assert_ok()
            .assert_json_path("result.resultType", "complete");
    }

    Ok(())
}

#[laravel::test]
async fn a_modern_client_must_mirror_its_body_in_headers(app: Application) -> laravel::Result<()> {
    connected(&ALL).await?;

    modern(
        &app,
        "tools/call",
        Some("stop_service"),
        json!({ "name": "list_servers" }),
    )
    .await
    .assert_status(400)
    .assert_json_path("error.code", -32020);
    modern(&app, "tools/call", None, json!({ "name": "list_servers" }))
        .await
        .assert_status(400)
        .assert_json_path("error.code", -32020);
    app.post("/mcp")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("mcp-protocol-version", MODERN)
        .header("mcp-method", "tools/list")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await
        .assert_status(400)
        .assert_json_path("error.code", -32020);

    app.post("/mcp")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("mcp-protocol-version", "2030-01-01")
        .header("mcp-method", "tools/list")
        .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list",
            "params": { "_meta": { "io.modelcontextprotocol/protocolVersion": "2030-01-01" } } }))
        .await
        .assert_status(400)
        .assert_json_path("error.code", -32022)
        .assert_json_path("error.data.requested", "2030-01-01");

    Ok(())
}

#[laravel::test]
async fn bad_messages_get_their_json_rpc_codes(app: Application) -> laravel::Result<()> {
    connected(&ALL).await?;

    for (body, code) in [
        ("{not json", -32700),
        (r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#, -32600),
        (r#"{"id":1,"method":"ping"}"#, -32600),
        (r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#, -32600),
    ] {
        app.post("/mcp")
            .header("authorization", format!("Bearer {TOKEN}"))
            .header("content-type", "application/json")
            .body(body)
            .await
            .assert_status(400)
            .assert_json_path("error.code", code);
    }
    rpc(&app, TOKEN, "resources/list", json!({}))
        .await
        .assert_ok()
        .assert_json_path("error.code", -32601);
    modern(&app, "resources/list", None, json!({}))
        .await
        .assert_not_found()
        .assert_json_path("error.code", -32601);
    rpc(&app, TOKEN, "tools/call", json!([1]))
        .await
        .assert_json_path("error.code", -32602);
    rpc(&app, TOKEN, "tools/call", json!({ "name": "rm_rf" }))
        .await
        .assert_json_path("error.code", -32602);

    Ok(())
}

#[laravel::test]
async fn requests_are_limited_per_user(app: Application) -> laravel::Result<()> {
    connected(&[TokenScope::Read]).await?;

    for _ in 0..120 {
        rpc(&app, TOKEN, "ping", json!({})).await.assert_ok();
    }
    rpc(&app, TOKEN, "ping", json!({})).await.assert_status(429);

    Ok(())
}
