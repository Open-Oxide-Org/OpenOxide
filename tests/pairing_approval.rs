//! A scanned code waits for its owner: claim, allow or deny, then one token collection.

#[path = "support/mcp.rs"]
mod support;

use app::models::{ApiToken, PairingCode, Workspace};
use laravel::model::update;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use support::user;

async fn code(app: &Application, owner: &app::models::User) -> Value {
    app.post("/settings/pairing-tokens")
        .acting_as(owner)
        .json(json!({}))
        .await
        .assert_status(201)
        .json()
}

async fn claim(app: &Application, code: &Value) -> TestResponse {
    app.post("/api/v1/pairing-tokens/claim")
        .header("accept", "application/json")
        .json(json!({
            "code": code["code"],
            "device_name": "OnePlus Nord CE5",
            "platform": "android",
            "os_version": "16",
            "app_version": "1.4.0",
        }))
        .await
}

async fn claimed(app: &Application, code: &Value) -> Value {
    claim(app, code).await.assert_status(201).json()
}

async fn poll(app: &Application, claim: &Value, secret: &str) -> TestResponse {
    let path = format!(
        "/api/v1/pairing-tokens/claim/{}",
        claim["claim_id"].as_str().expect("claim id")
    );
    app.get(&path)
        .header("accept", "application/json")
        .header("x-poll-secret", secret.to_string())
        .await
}

fn secret(claim: &Value) -> &str {
    claim["poll_secret"].as_str().expect("poll secret")
}

async fn status(app: &Application, owner: &app::models::User, code: &Value) -> TestResponse {
    app.get(&format!("/settings/pairing-tokens/{}/status", code["id"]))
        .acting_as(owner)
        .header("accept", "application/json")
        .await
}

async fn decide(app: &Application, owner: &app::models::User, code: &Value, action: &str, body: Value) -> TestResponse {
    app.post(&format!("/settings/pairing-tokens/{}/{action}", code["id"]))
        .acting_as(owner)
        .header("accept", "application/json")
        .json(body)
        .await
}

async fn lapse() -> laravel::Result<()> {
    let mut stored = PairingCode::query().first().await?.expect("a stored code");
    update!(stored {
        expires_at: laravel::now() - 1.seconds(),
    })
    .await?;
    Ok(())
}

async fn api_me(app: &Application, token: &str) -> TestResponse {
    app.get("/api/v1/me")
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {token}"))
        .await
}

#[laravel::test]
async fn an_allowed_phone_collects_its_token_once(app: Application) -> laravel::Result<()> {
    let owner = user("allow@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let code = code(&app, &owner).await;
    status(&app, &owner, &code)
        .await
        .assert_ok()
        .assert_json_path("status", "waiting");

    let claim_response = claimed(&app, &code).await;
    assert_eq!(claim_response["status"], "claimed");
    assert!(claim_response.get("token").is_none(), "{claim_response}");
    assert_eq!(ApiToken::query().count().await?, 0);
    status(&app, &owner, &code)
        .await
        .assert_json_path("status", "claimed")
        .assert_json_path("device_name", "OnePlus Nord CE5")
        .assert_json_path("platform", "android")
        .assert_json_path("os_version", "16")
        .assert_json_path("app_version", "1.4.0");
    poll(&app, &claim_response, secret(&claim_response))
        .await
        .assert_ok()
        .assert_json_path("status", "claimed")
        .assert_json_missing_path("token");

    // The code is spent: no second phone, and no one-step trade around the owner.
    claim(&app, &code).await.assert_unauthorized();
    app.post("/api/v1/pairing-tokens/exchange")
        .header("accept", "application/json")
        .json(json!({ "code": code["code"], "device_name": "Other" }))
        .await
        .assert_unauthorized();

    decide(&app, &owner, &code, "approve", json!({ "scopes": ["deploy"] }))
        .await
        .assert_ok()
        .assert_json_path("status", "approved");

    let answer = poll(&app, &claim_response, secret(&claim_response)).await;
    let delivered: Value = answer
        .assert_ok()
        .assert_json_path("status", "approved")
        .assert_json_path("scopes", json!(["read", "deploy"]))
        .json();
    let token = delivered["token"].as_str().expect("token");
    api_me(&app, token)
        .await
        .assert_ok()
        .assert_json_path("scopes", json!(["read", "deploy"]));
    let record = ApiToken::query().first().await?.expect("the phone's token");
    assert_eq!(record.name, "OnePlus Nord CE5");
    assert!(token.starts_with(&record.prefix));

    poll(&app, &claim_response, secret(&claim_response))
        .await
        .assert_ok()
        .assert_json_path("status", "consumed")
        .assert_json_missing_path("token");
    decide(&app, &owner, &code, "approve", json!({}))
        .await
        .assert_status(409);
    decide(&app, &owner, &code, "deny", json!({})).await.assert_status(409);

    Ok(())
}

#[laravel::test]
async fn a_second_phone_of_the_same_name_is_numbered(app: Application) -> laravel::Result<()> {
    let owner = user("twice@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    for _ in 0..2 {
        let code = code(&app, &owner).await;
        claimed(&app, &code).await;
        decide(&app, &owner, &code, "approve", json!({})).await.assert_ok();
    }
    let names: Vec<String> = ApiToken::query()
        .order_by(ApiToken::id.asc())
        .get()
        .await?
        .into_iter()
        .map(|token| token.name)
        .collect();
    assert_eq!(names, ["OnePlus Nord CE5", "OnePlus Nord CE5 (2)"]);

    Ok(())
}

#[laravel::test]
async fn a_denied_phone_gets_nothing(app: Application) -> laravel::Result<()> {
    let owner = user("deny@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let code = code(&app, &owner).await;
    let claim = claimed(&app, &code).await;
    decide(&app, &owner, &code, "deny", json!({}))
        .await
        .assert_ok()
        .assert_json_path("status", "denied");
    poll(&app, &claim, secret(&claim))
        .await
        .assert_ok()
        .assert_json_path("status", "denied")
        .assert_json_missing_path("token");
    decide(&app, &owner, &code, "approve", json!({}))
        .await
        .assert_status(409);
    assert_eq!(ApiToken::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn the_owner_cannot_add_scopes(app: Application) -> laravel::Result<()> {
    let owner = user("scopes@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let code = code(&app, &owner).await;
    claimed(&app, &code).await;
    decide(&app, &owner, &code, "approve", json!({ "scopes": ["secrets"] }))
        .await
        .assert_status(422);
    assert_eq!(ApiToken::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn an_unanswered_claim_expires(app: Application) -> laravel::Result<()> {
    let owner = user("late@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let code = code(&app, &owner).await;
    let claim = claimed(&app, &code).await;
    lapse().await?;
    status(&app, &owner, &code).await.assert_json_path("status", "expired");
    decide(&app, &owner, &code, "approve", json!({}))
        .await
        .assert_status(409);
    poll(&app, &claim, secret(&claim))
        .await
        .assert_json_path("status", "expired")
        .assert_json_missing_path("token");

    Ok(())
}

#[laravel::test]
async fn an_approval_never_collected_leaves_no_token(app: Application) -> laravel::Result<()> {
    let owner = user("uncollected@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let code = code(&app, &owner).await;
    let claim = claimed(&app, &code).await;
    decide(&app, &owner, &code, "approve", json!({})).await.assert_ok();
    lapse().await?;
    poll(&app, &claim, secret(&claim))
        .await
        .assert_json_path("status", "expired")
        .assert_json_missing_path("token");
    assert_eq!(ApiToken::query().count().await?, 0);

    Ok(())
}

#[laravel::test]
async fn only_the_poll_secret_collects(app: Application) -> laravel::Result<()> {
    let owner = user("secret@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let code = code(&app, &owner).await;
    let claim = claimed(&app, &code).await;
    decide(&app, &owner, &code, "approve", json!({})).await.assert_ok();
    for wrong in ["", "nope", code["code"].as_str().expect("code")] {
        poll(&app, &claim, wrong)
            .await
            .assert_unauthorized()
            .assert_json_path("code", "invalid_pairing_claim");
    }
    poll(&app, &claim, secret(&claim))
        .await
        .assert_json_path("status", "approved");

    Ok(())
}

#[laravel::test]
async fn another_user_cannot_see_or_answer_a_claim(app: Application) -> laravel::Result<()> {
    let owner = user("owner@example.com").await?;
    Workspace::open(&owner, "mine", false).await?;
    let stranger = user("stranger@example.com").await?;
    Workspace::open(&stranger, "theirs", false).await?;
    let code = code(&app, &owner).await;
    claimed(&app, &code).await;

    status(&app, &stranger, &code).await.assert_not_found();
    decide(&app, &stranger, &code, "approve", json!({}))
        .await
        .assert_not_found();
    decide(&app, &stranger, &code, "deny", json!({}))
        .await
        .assert_not_found();
    status(&app, &owner, &code).await.assert_json_path("status", "claimed");
    assert_eq!(ApiToken::query().count().await?, 0);

    Ok(())
}
