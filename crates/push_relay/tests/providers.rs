//! The real FCM and APNs senders against a local server, with keys generated per run.

use push_relay::apns::{Apns, ApnsCredentials};
use push_relay::fcm::Fcm;
use push_relay::{Message, SendError, Sender};
use rsa::pkcs8::{EncodePrivateKey, LineEnding};
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn message(platform: &str, token: &str) -> Message {
    serde_json::from_value(json!({
        "platform": platform,
        "token": token,
        "title": "Title",
        "body": "Body",
        "data": { "route": "/services/7", "service_id": 7 },
        "collapse_key": "notification-1",
    }))
    .unwrap()
}

fn fcm(server: &MockServer) -> Fcm {
    let key = rsa::RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
    let account = json!({
        "project_id": "demo",
        "client_email": "relay@demo.iam.gserviceaccount.com",
        "private_key": key.to_pkcs8_pem(LineEnding::LF).unwrap().as_str(),
        "token_uri": format!("{}/token", server.uri()),
    });

    Fcm::new(&account.to_string(), None, &server.uri()).unwrap()
}

fn apns(server: &MockServer) -> Apns {
    let pem = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
        .unwrap()
        .serialize_pem();
    let credentials = ApnsCredentials {
        key_id: "KEY",
        team_id: "TEAM",
        bundle_id: "io.example.app",
        private_key_pem: &pem,
    };

    Apns::new(credentials, &server.uri()).unwrap()
}

#[tokio::test]
async fn fcm_fetches_one_access_token_and_prunes_only_unregistered_devices() {
    let server = MockServer::start().await;
    Mock::given(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "access", "expires_in": 3600 })))
        .expect(1)
        .mount(&server)
        .await;
    let answer = |status: u16, code: &str| {
        ResponseTemplate::new(status).set_body_json(json!({ "error": { "details": [{ "errorCode": code }] } }))
    };
    for response in [
        ResponseTemplate::new(200),
        answer(404, "UNREGISTERED"),
        answer(400, "INVALID_ARGUMENT"),
    ] {
        Mock::given(method("POST"))
            .and(path("/v1/projects/demo/messages:send"))
            .and(header("authorization", "Bearer access"))
            .respond_with(response)
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    let sender = fcm(&server);
    let message = message("fcm", "device");

    assert_eq!(sender.send(&message).await, Ok(()));
    assert_eq!(sender.send(&message).await, Err(SendError::InvalidToken));
    assert_eq!(
        sender.send(&message).await,
        Err(SendError::Failed("FCM answered 400 INVALID_ARGUMENT".to_string()))
    );

    let requests = server.received_requests().await.unwrap();
    let sent: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(sent["message"]["token"], "device");
    assert_eq!(sent["message"]["data"]["service_id"], "7");
    assert_eq!(sent["message"]["android"]["collapse_key"], "notification-1");
}

#[tokio::test]
async fn apns_signs_the_request_and_prunes_gone_devices() {
    let server = MockServer::start().await;
    Mock::given(path("/3/device/abc123"))
        .and(header("apns-topic", "io.example.app"))
        .and(header("apns-collapse-id", "notification-1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(path("/3/device/dead"))
        .respond_with(ResponseTemplate::new(410).set_body_json(json!({ "reason": "Unregistered" })))
        .mount(&server)
        .await;
    Mock::given(path("/3/device/beef"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({ "reason": "BadDeviceToken" })))
        .mount(&server)
        .await;
    let sender = apns(&server);

    assert_eq!(sender.send(&message("apns", "abc123")).await, Ok(()));
    assert_eq!(
        sender.send(&message("apns", "dead")).await,
        Err(SendError::InvalidToken)
    );
    assert_eq!(
        sender.send(&message("apns", "beef")).await,
        Err(SendError::Failed("APNs answered 400 BadDeviceToken".to_string()))
    );

    let request = &server.received_requests().await.unwrap()[0];
    let sent: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(sent["aps"]["alert"]["title"], "Title");
    assert_eq!(sent["body"]["route"], "/services/7");
    let bearer = request.headers["authorization"].to_str().unwrap();
    let jwt = jsonwebtoken::decode_header(bearer.strip_prefix("Bearer ").unwrap()).unwrap();
    assert_eq!(jwt.kid.as_deref(), Some("KEY"));
}

#[tokio::test]
async fn a_transport_error_does_not_reveal_the_device_token() {
    let server = MockServer::start().await;
    let mut sender_server = Some(server);
    let sender = apns(sender_server.as_ref().unwrap());
    sender_server.take();

    let Err(SendError::Failed(reason)) = sender.send(&message("apns", "cafe1234")).await else {
        panic!("a stopped server cannot accept the push");
    };

    assert!(!reason.contains("cafe1234"), "{reason}");
}
