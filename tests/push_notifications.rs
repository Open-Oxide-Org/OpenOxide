//! New inbox notifications reaching phones through a local stand-in for the push relay.

use std::cell::RefCell;
use std::net::TcpListener;
use std::time::Duration;

use app::models::{
    ApiToken, DevicePlatform, InAppNotification, NotificationLevel, PushDevice, PushProvider, User, Workspace,
};
use app::services::push::{Destination, plain_message};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

thread_local! {
    // The address has to be configured before the app exists, and the mock server after.
    static RELAY: RefCell<Option<TcpListener>> = const { RefCell::new(None) };
}

fn app_with_relay() -> Application {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let url = format!("http://{}", listener.local_addr().expect("a bound port"));
    RELAY.set(Some(listener));

    app::testing::configure()
        .with_env("PUSH_RELAY_URL", url)
        .with_env("PUSH_RELAY_AUTH_TOKEN", "relay-secret")
        .create()
}

async fn relay(reply: ResponseTemplate) -> MockServer {
    let listener = RELAY.take().expect("app_with_relay ran");
    let server = MockServer::builder().listener(listener).start().await;
    Mock::given(method("POST"))
        .and(path("/v1/send"))
        .and(header("authorization", "Bearer relay-secret"))
        .respond_with(reply)
        .mount(&server)
        .await;

    server
}

fn accepted() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({ "results": [] }))
}

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Push User",
        email: email,
        password: "password123",
    })
    .await
}

async fn device(owner: &User, workspace: &Workspace, token: &str, platform: DevicePlatform) -> laravel::Result<u64> {
    let api_token = create!(ApiToken {
        user_id: owner.id,
        workspace_id: Some(workspace.id),
        name: "phone",
        prefix: "oxo_test",
        token_hash: ApiToken::hash(&format!("{token}-{}", owner.id)),
    })
    .await?;
    let device = create!(PushDevice {
        user_id: owner.id,
        workspace_id: workspace.id,
        api_token_id: api_token.id,
        installation_id: format!("install-{token}"),
        name: "Phone",
        platform: platform,
        provider: PushProvider::OpenoxideRelay,
        push_token: token,
        last_seen_at: laravel::now(),
    })
    .await?;

    Ok(device.id)
}

async fn notify(owner: &User, workspace: &Workspace, body: &str) {
    InAppNotification::push(
        owner.id,
        Some(workspace.id),
        NotificationLevel::Error,
        "Deployment #41 failed (web)",
        body,
        Some("/services/7"),
    )
    .await;
}

/// Dispatch is spawned, so wait for it; then a little longer to catch anything extra.
async fn requests(server: &MockServer, expected: usize) -> Vec<Value> {
    for _ in 0..200 {
        if server.received_requests().await.unwrap_or_default().len() >= expected {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;

    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|request| serde_json::from_slice(&request.body).expect("JSON"))
        .collect()
}

#[laravel::test(app = app_with_relay)]
async fn a_new_notification_reaches_only_the_recipients_phones_in_its_workspace(
    _app: Application,
) -> laravel::Result<()> {
    let server = relay(accepted()).await;
    let owner = user("push@example.com").await?;
    let colleague = user("colleague@example.com").await?;
    let mine = Workspace::open(&owner, "mine", false).await?;
    let other = Workspace::open(&owner, "other", false).await?;
    let theirs = Workspace::open(&colleague, "theirs", false).await?;
    device(&owner, &mine, "android", DevicePlatform::Android).await?;
    device(&owner, &mine, "apple", DevicePlatform::Ios).await?;
    device(&owner, &other, "elsewhere", DevicePlatform::Android).await?;
    device(&colleague, &theirs, "colleague", DevicePlatform::Android).await?;

    notify(&owner, &mine, "Refused (`app::actions::Deploy`): `app::Error::Busy`").await;
    let sent = requests(&server, 1).await;
    // An unread repeat must not buzz the phone again.
    notify(&owner, &mine, "Refused (`app::actions::Deploy`): `app::Error::Busy`").await;

    assert_eq!(requests(&server, 1).await.len(), 1);
    let messages = sent[0]["messages"].as_array().expect("messages");
    let tokens: Vec<_> = messages.iter().map(|message| &message["token"]).collect();
    assert_eq!(tokens, ["android", "apple"]);
    assert_eq!(messages[0]["platform"], "fcm");
    assert_eq!(messages[1]["platform"], "apns");
    assert_eq!(messages[0]["title"], "Deployment #41 failed (web)");
    assert_eq!(messages[0]["body"], "Refused: Busy");
    assert_eq!(messages[0]["data"]["route"], "/logs/41?kind=deployment");
    assert_eq!(messages[0]["data"]["deployment_id"], 41);
    assert_eq!(messages[0]["data"]["service_id"], 7);
    assert_eq!(messages[0]["data"]["installation_id"], "install-android");

    Ok(())
}

#[laravel::test(app = app_with_relay)]
async fn tokens_the_relay_calls_invalid_are_forgotten(_app: Application) -> laravel::Result<()> {
    let server = relay(ResponseTemplate::new(200).set_body_json(json!({ "results": [
        { "index": 0, "status": "invalid_token", "success": false, "invalid_token": true },
        { "index": 1, "status": "failed", "success": false, "invalid_token": false },
    ] })))
    .await;
    let owner = user("prune@example.com").await?;
    let workspace = Workspace::open(&owner, "prune", false).await?;
    let gone = device(&owner, &workspace, "gone", DevicePlatform::Android).await?;
    let kept = device(&owner, &workspace, "kept", DevicePlatform::Android).await?;

    notify(&owner, &workspace, "broke").await;
    requests(&server, 1).await;

    assert!(PushDevice::find(gone).await?.is_none());
    assert!(PushDevice::find(kept).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn without_a_relay_the_inbox_still_fills_and_devices_stay(_app: Application) -> laravel::Result<()> {
    let owner = user("quiet@example.com").await?;
    let workspace = Workspace::open(&owner, "quiet", false).await?;
    let id = device(&owner, &workspace, "token", DevicePlatform::Android).await?;
    let http = laravel::http::client::fake();

    notify(&owner, &workspace, "broke").await;
    tokio::time::sleep(Duration::from_millis(150)).await;

    http.assert_sent_count(0);
    assert!(PushDevice::find(id).await?.is_some());
    assert_eq!(InAppNotification::query().count().await?, 1);

    Ok(())
}

#[test]
fn a_tap_opens_the_closest_screen() {
    let of = |url, title| Destination::of(url, title).route();

    assert_eq!(of(Some("/services/3"), "Backup failed"), "/services/3");
    assert_eq!(of(Some("/servers/9?tab=x"), "Server offline"), "/servers/9");
    assert_eq!(of(Some("/certificates"), "Certificate"), "/notifications");
    assert_eq!(of(None, "Deployment #2 failed"), "/notifications");
}

#[test]
fn code_paths_are_left_out_of_the_body() {
    assert_eq!(plain_message("No server (`app::Server::find`)."), "No server.");
    assert_eq!(plain_message("Set `HOME` (see `docs`)"), "Set HOME (see docs)");
    assert_eq!(plain_message("A lone ` stays"), "A lone ` stays");
}
