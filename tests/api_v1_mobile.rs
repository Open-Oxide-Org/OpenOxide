//! `/api/v1` as the mobile app uses it: start, metrics, inbox, push devices and QR pairing.

#[path = "support/api_token.rs"]
mod api_token;
#[path = "support/mcp.rs"]
mod support;

use api_token::bearer;
use app::models::{
    ApiToken, InAppNotification, NotificationLevel, PairingCode, PushDevice, Resolution, ServerMetric, TokenScope,
    User, Workspace,
};
use laravel::db::Json;
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::{Stack, stack, user};

struct Mobile {
    owner: User,
    workspace: Workspace,
    authorization: String,
    stack: Stack,
}

/// A full-access token on a new team workspace with one server and service.
async fn mobile(email: &str, name: &str) -> laravel::Result<Mobile> {
    let owner = user(email).await?;
    let workspace = Workspace::open(&owner, name, false).await?;
    let authorization = bearer(&owner).await?;
    let stack = stack(&owner, &workspace, name).await?;

    Ok(Mobile {
        owner,
        workspace,
        authorization,
        stack,
    })
}

async fn scoped(owner: &User, workspace: &Workspace, scopes: &[TokenScope]) -> laravel::Result<String> {
    let token = format!("oxo_{}", laravel::str::random(40));
    create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "scoped",
        prefix: &token[..12],
        token_hash: ApiToken::hash(&token),
        scopes: Some(Json(scopes.to_vec())),
    })
    .await?;

    Ok(format!("Bearer {token}"))
}

async fn get(app: &Application, authorization: &str, path: &str) -> TestResponse {
    app.get(path)
        .header("accept", "application/json")
        .header("authorization", authorization.to_string())
        .await
}

async fn post(app: &Application, authorization: &str, path: &str, body: Value) -> TestResponse {
    app.post(path)
        .header("accept", "application/json")
        .header("authorization", authorization.to_string())
        .json(body)
        .await
}

async fn delete(app: &Application, authorization: &str, path: &str) -> TestResponse {
    app.delete(path)
        .header("accept", "application/json")
        .header("authorization", authorization.to_string())
        .await
}

async fn exchange(app: &Application, code: &str) -> TestResponse {
    app.post("/api/v1/pairing-tokens/exchange")
        .header("accept", "application/json")
        .json(json!({ "code": code, "device_name": "Pixel" }))
        .await
}

#[laravel::test]
async fn starting_a_service_takes_write_or_deploy_and_stays_in_its_workspace(app: Application) -> laravel::Result<()> {
    let mine = mobile("start@example.com", "mine").await?;
    let theirs = mobile("other-start@example.com", "theirs").await?;
    let path = format!("/api/v1/services/{}/start", mine.stack.service.id);

    let reader = scoped(&mine.owner, &mine.workspace, &[TokenScope::Read, TokenScope::Dangerous]).await?;
    post(&app, &reader, &path, json!({}))
        .await
        .assert_forbidden()
        .assert_json_path("code", "insufficient_scope");
    post(&app, &theirs.authorization, &path, json!({}))
        .await
        .assert_not_found();

    // Past the scope check, the request reaches the action, which has no server to start on.
    let mut service = mine.stack.service.clone();
    update!(service { server_id: None::<u64> }).await?;
    for scope in [TokenScope::Write, TokenScope::Deploy] {
        let token = scoped(&mine.owner, &mine.workspace, &[scope]).await?;
        post(&app, &token, &path, json!({}))
            .await
            .assert_status(409)
            .assert_json_path("code", "host_unavailable");
    }

    Ok(())
}

#[laravel::test]
async fn metrics_report_the_newest_sample(app: Application) -> laravel::Result<()> {
    let mine = mobile("metrics@example.com", "mine").await?;
    let theirs = mobile("other-metrics@example.com", "theirs").await?;
    let path = format!("/api/v1/servers/{}/metrics", mine.stack.server.id);

    get(&app, &mine.authorization, &path)
        .await
        .assert_ok()
        .assert_json_path("cpu_percent", Value::Null)
        .assert_json_path("sampled_at", Value::Null);
    create!(ServerMetric {
        server_id: mine.stack.server.id,
        cpu_percent: 42.0,
        mem_used: 1_i64,
        mem_total: 4_i64,
        disk_used: 1_i64,
        disk_total: 2_i64,
        load1: 0.5,
        recorded_at: laravel::now(),
    })
    .await?;
    get(&app, &mine.authorization, &path)
        .await
        .assert_ok()
        .assert_json_path("cpu_percent", 42.0)
        .assert_json_path("memory_percent", 25.0)
        .assert_json_path("disk_percent", 50.0);

    get(&app, &theirs.authorization, &path).await.assert_not_found();
    let writer = scoped(&mine.owner, &mine.workspace, &[TokenScope::Write]).await?;
    get(&app, &writer, &path).await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn metrics_history_covers_the_asked_range(app: Application) -> laravel::Result<()> {
    let mine = mobile("history@example.com", "mine").await?;
    let path = format!("/api/v1/servers/{}/metrics", mine.stack.server.id);
    for (resolution, minutes, cpu_percent) in [
        (Resolution::OneMinute, 30, 10.0),
        (Resolution::OneMinute, 2, 20.0),
        (Resolution::TenMinutes, 8 * 60, 30.0),
        (Resolution::TenMinutes, 60, 40.0),
    ] {
        create!(ServerMetric {
            server_id: mine.stack.server.id,
            resolution: resolution,
            cpu_percent: cpu_percent,
            mem_used: 1_i64,
            mem_total: 4_i64,
            disk_used: 0_i64,
            disk_total: 0_i64,
            load1: 0.5,
            recorded_at: laravel::now() - (minutes as i64).minutes(),
        })
        .await?;
    }

    let hour: Value = get(&app, &mine.authorization, &path)
        .await
        .assert_ok()
        .assert_json_path("range", "1h")
        .assert_json_path("history_available", true)
        .assert_json_path("history.0.cpu_percent", 10.0)
        .assert_json_path("history.0.memory_percent", 25.0)
        .assert_json_path("history.0.disk_percent", Value::Null)
        .assert_json_path("history.1.cpu_percent", 20.0)
        .json();
    assert_eq!(hour["history"].as_array().map(Vec::len), Some(2), "{hour}");
    assert!(hour["history"][0]["timestamp"].is_string(), "{hour}");

    for (range, points) in [("6h", 1), ("12h", 2)] {
        let body: Value = get(&app, &mine.authorization, &format!("{path}?range={range}"))
            .await
            .assert_ok()
            .assert_json_path("range", range)
            .json();
        assert_eq!(body["history"].as_array().map(Vec::len), Some(points), "{body}");
    }
    get(&app, &mine.authorization, &format!("{path}?range=2y"))
        .await
        .assert_ok()
        .assert_json_path("range", "1h");

    Ok(())
}

#[laravel::test]
async fn a_paired_phone_can_deploy_restart_and_stop(app: Application) -> laravel::Result<()> {
    let mine = mobile("phone-actions@example.com", "mine").await?;
    let pairing: Value = app
        .post("/settings/pairing-tokens")
        .acting_as(&mine.owner)
        .json(json!({}))
        .await
        .assert_status(201)
        .assert_json_path("scopes", json!(["read", "logs", "deploy", "write", "dangerous"]))
        .json();
    let paired: Value = exchange(&app, pairing["code"].as_str().expect("code"))
        .await
        .assert_status(201)
        .json();
    let phone = format!("Bearer {}", paired["token"].as_str().expect("token"));
    // The browser's active workspace holds the code, so the service has to be in it.
    let workspace = Workspace::find_or_fail(paired["workspace"]["id"].as_u64().expect("workspace")).await?;
    let stack = stack(&mine.owner, &workspace, "phone").await?;
    let service = format!("/api/v1/services/{}", stack.service.id);

    let _queue = queue::fake();
    post(
        &app,
        &phone,
        &format!("{service}/deployments"),
        json!({ "request_id": "4b4c6f0e-8d0e-4c2e-9a57-3f1f6c1c2a11" }),
    )
    .await
    .assert_status(202);
    // With no server behind it, reaching the action means the scope check passed.
    let mut unplaced = stack.service.clone();
    update!(unplaced { server_id: None::<u64> }).await?;
    for action in ["restart", "stop"] {
        let response = post(&app, &phone, &format!("{service}/{action}"), json!({})).await;
        assert_ne!(response.status(), 403, "{action}");
    }

    Ok(())
}

#[laravel::test]
async fn the_inbox_is_scoped_to_the_tokens_workspace(app: Application) -> laravel::Result<()> {
    let mine = mobile("inbox@example.com", "mine").await?;
    let second = Workspace::open(&mine.owner, "Second", false).await?;
    let elsewhere = scoped(&mine.owner, &second, &[TokenScope::Read]).await?;
    for (workspace, title) in [
        (mine.workspace.id, "one"),
        (mine.workspace.id, "two"),
        (second.id, "far"),
    ] {
        InAppNotification::push(
            mine.owner.id,
            Some(workspace),
            NotificationLevel::Error,
            title,
            "body",
            None,
        )
        .await;
    }

    let inbox: Value = get(&app, &mine.authorization, "/api/v1/notifications?max_page_size=1")
        .await
        .assert_ok()
        .assert_json_path("unread_count", 2)
        .assert_json_path("results.0.title", "two")
        .json();
    assert!(inbox["next_page_token"].is_string(), "{inbox}");
    let path = format!("/api/v1/notifications/{}/read", inbox["results"][0]["id"]);

    post(&app, &elsewhere, &path, json!({})).await.assert_not_found();
    post(&app, &mine.authorization, &path, json!({}))
        .await
        .assert_status(204);
    get(&app, &mine.authorization, "/api/v1/notifications")
        .await
        .assert_json_path("unread_count", 1);
    post(&app, &mine.authorization, "/api/v1/notifications/read-all", json!({}))
        .await
        .assert_status(204);
    get(&app, &mine.authorization, "/api/v1/notifications")
        .await
        .assert_json_path("unread_count", 0);
    get(&app, &elsewhere, "/api/v1/notifications")
        .await
        .assert_json_path("unread_count", 1);

    let writer = scoped(&mine.owner, &mine.workspace, &[TokenScope::Write]).await?;
    get(&app, &writer, "/api/v1/notifications").await.assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn a_device_registers_once_and_never_shows_its_push_token(app: Application) -> laravel::Result<()> {
    let mine = mobile("devices@example.com", "mine").await?;
    let theirs = mobile("other-devices@example.com", "theirs").await?;
    let body = json!({
        "installation_id": "install-1",
        "name": "Pixel",
        "platform": "android",
        "provider": "unified_push",
        "push_token": "https://push.example.com/secret-endpoint",
    });

    let device: Value = post(&app, &mine.authorization, "/api/v1/devices", body.clone())
        .await
        .assert_status(201)
        .json();
    post(&app, &mine.authorization, "/api/v1/devices", body.clone())
        .await
        .assert_status(200)
        .assert_json_path("id", device["id"].clone());
    let listed: Value = get(&app, &mine.authorization, "/api/v1/devices")
        .await
        .assert_ok()
        .json();
    assert_eq!(listed["results"].as_array().map(Vec::len), Some(1));
    assert!(!format!("{device}{listed}").contains("secret-endpoint"), "{listed}");

    let mut unknown = body;
    unknown["provider"] = json!("expo");
    post(&app, &mine.authorization, "/api/v1/devices", unknown)
        .await
        .assert_status(422);

    let path = format!("/api/v1/devices/{}", device["id"]);
    get(&app, &theirs.authorization, "/api/v1/devices")
        .await
        .assert_json_path("results", json!([]));
    delete(&app, &theirs.authorization, &path).await.assert_not_found();
    let writer = scoped(&mine.owner, &mine.workspace, &[TokenScope::Write]).await?;
    delete(&app, &writer, &path).await.assert_forbidden();
    delete(&app, &mine.authorization, &path).await.assert_status(204);
    assert_eq!(PushDevice::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn a_pairing_code_signs_a_phone_in_once(app: Application) -> laravel::Result<()> {
    let mine = mobile("pair@example.com", "mine").await?;

    let pairing: Value = post(&app, &mine.authorization, "/api/v1/pairing-tokens", json!({}))
        .await
        .assert_status(201)
        .assert_json_path("scopes", json!(["read", "logs", "deploy", "write", "dangerous"]))
        .json();
    let code = pairing["code"].as_str().expect("code");
    let payload = pairing["qr_payload"].as_str().expect("payload");
    assert!(payload.starts_with("openoxide://pair?v=1&url="), "{payload}");
    assert!(payload.contains(code) && !payload.contains("oxo_"), "{payload}");

    let paired: Value = exchange(&app, code).await.assert_status(201).json();
    let phone = format!("Bearer {}", paired["token"].as_str().expect("token"));
    get(&app, &phone, "/api/v1/me")
        .await
        .assert_ok()
        .assert_json_path("workspace.id", mine.workspace.id)
        .assert_json_path("scopes", json!(["read", "logs", "deploy", "write", "dangerous"]));
    assert!(paired["expires_at"].is_string(), "{paired}");
    exchange(&app, code)
        .await
        .assert_unauthorized()
        .assert_json_path("code", "invalid_pairing_code");
    exchange(&app, "nope").await.assert_unauthorized();

    Ok(())
}

#[laravel::test]
async fn a_pairing_code_expires(app: Application) -> laravel::Result<()> {
    let mine = mobile("expiry@example.com", "mine").await?;
    let pairing: Value = post(&app, &mine.authorization, "/api/v1/pairing-tokens", json!({}))
        .await
        .assert_status(201)
        .json();
    let mut stored = PairingCode::query().first().await?.expect("a stored code");
    update!(stored {
        expires_at: laravel::now() - 1.seconds(),
    })
    .await?;
    let tokens = ApiToken::query().count().await?;

    exchange(&app, pairing["code"].as_str().expect("code"))
        .await
        .assert_unauthorized();
    assert_eq!(ApiToken::query().count().await?, tokens);

    Ok(())
}

#[laravel::test]
async fn pairing_never_widens_the_issuers_access(app: Application) -> laravel::Result<()> {
    let mine = mobile("narrow@example.com", "mine").await?;
    let path = "/api/v1/pairing-tokens";

    let reader = scoped(&mine.owner, &mine.workspace, &[TokenScope::Read]).await?;
    post(&app, &reader, path, json!({})).await.assert_forbidden();

    let writer = scoped(&mine.owner, &mine.workspace, &[TokenScope::Write]).await?;
    post(&app, &writer, path, json!({ "scopes": ["dangerous"] }))
        .await
        .assert_forbidden();
    post(&app, &mine.authorization, path, json!({ "scopes": ["secrets"] }))
        .await
        .assert_status(422);

    // Revoking the issuer takes its unused codes with it.
    let pairing: Value = post(&app, &writer, path, json!({})).await.assert_status(201).json();
    ApiToken::query().filter(ApiToken::name.eq("scoped")).delete().await?;
    exchange(&app, pairing["code"].as_str().expect("code"))
        .await
        .assert_unauthorized();

    app.post("/settings/pairing-tokens")
        .acting_as(&mine.owner)
        .json(json!({}))
        .await
        .assert_status(201);

    Ok(())
}
