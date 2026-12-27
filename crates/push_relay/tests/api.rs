use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use push_relay::{Message, RateLimiter, Relay, SendError, Sender, router};
use serde_json::{Value, json};

#[derive(Default)]
struct Mock {
    sent: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Sender for Mock {
    async fn send(&self, message: &Message) -> Result<(), SendError> {
        match message.token.as_str() {
            "gone" => Err(SendError::InvalidToken),
            "broken" => Err(SendError::Failed("provider down".to_string())),
            token => {
                self.sent.lock().unwrap().push(token.to_string());
                Ok(())
            }
        }
    }
}

fn relay(fcm: Option<Arc<Mock>>) -> Relay {
    Relay {
        fcm: fcm.map(|mock| mock as Arc<dyn Sender>),
        apns: None,
        auth_token: None,
        limiter: RateLimiter::new(100, Duration::from_secs(60)),
        trust_proxy: false,
    }
}

async fn serve(relay: Relay) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let service = router(relay).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });

    url
}

#[allow(deprecated)]
async fn send(url: &str, bearer: Option<&str>, body: Value) -> (u16, Value) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut request = reqwest::Client::new().post(format!("{url}/v1/send")).json(&body);
    if let Some(token) = bearer {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();

    (response.status().as_u16(), response.json().await.unwrap())
}

fn message(token: &str) -> Value {
    json!({ "platform": "fcm", "token": token, "title": "Title", "body": "Body" })
}

#[tokio::test]
#[allow(deprecated)]
async fn health_reports_which_platforms_are_configured() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let url = serve(relay(Some(Arc::default()))).await;

    let health: Value = reqwest::get(format!("{url}/health"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(health, json!({ "status": "ok", "fcm": true, "apns": false }));
}

#[tokio::test]
async fn a_batch_reports_each_token_without_echoing_it() {
    let mock: Arc<Mock> = Arc::default();
    let url = serve(relay(Some(mock.clone()))).await;

    let (status, body) = send(
        &url,
        None,
        json!({ "messages": [message("good"), message("gone"), message("broken")] }),
    )
    .await;

    assert_eq!(status, 200);
    let results = &body["results"];
    assert_eq!(results[0]["success"], true);
    assert_eq!(results[1]["invalid_token"], true);
    assert_eq!(results[1]["status"], "invalid_token");
    assert_eq!(results[2]["status"], "failed");
    assert_eq!(results[2]["invalid_token"], false);
    assert!(!body.to_string().contains("gone"));
    assert_eq!(*mock.sent.lock().unwrap(), ["good"]);
}

#[tokio::test]
async fn an_unconfigured_platform_answers_503() {
    let url = serve(relay(None)).await;

    let (status, body) = send(&url, None, message("token")).await;

    assert_eq!(status, 503);
    assert_eq!(body["results"][0]["status"], "not_configured");
}

#[tokio::test]
async fn the_bearer_token_is_required_when_set() {
    let mut guarded = relay(Some(Arc::default()));
    guarded.auth_token = Some("secret".to_string());
    let url = serve(guarded).await;

    assert_eq!(send(&url, None, message("t")).await.0, 401);
    assert_eq!(send(&url, Some("wrong"), message("t")).await.0, 401);
    assert_eq!(send(&url, Some("secret"), message("t")).await.0, 200);
}

#[tokio::test]
async fn the_limit_counts_every_message() {
    let mock: Arc<Mock> = Arc::default();
    let mut limited = relay(Some(mock.clone()));
    limited.limiter = RateLimiter::new(3, Duration::from_secs(60));
    let url = serve(limited).await;

    let batch = json!({ "messages": [message("a"), message("b")] });
    assert_eq!(send(&url, None, batch.clone()).await.0, 200);
    assert_eq!(send(&url, None, batch).await.0, 429);
    assert_eq!(mock.sent.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn unusable_input_is_refused_without_quoting_it() {
    let url = serve(relay(Some(Arc::default()))).await;

    let (status, body) = send(&url, None, json!({ "platform": "sms", "token": "private-token" })).await;
    assert_eq!(status, 422);
    assert!(!body.to_string().contains("private-token"));

    let traversal = json!({ "platform": "apns", "token": "../../x", "title": "T", "body": "B" });
    let (status, body) = send(&url, None, traversal).await;
    assert_eq!(status, 422);
    assert_eq!(body["results"][0]["status"], "invalid");

    assert_eq!(send(&url, None, json!({ "messages": [] })).await.0, 422);
}
