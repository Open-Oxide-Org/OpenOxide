//! FCM HTTP v1, authenticated with a service account.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::message::Message;
use crate::sender::{SendError, Sender, http_client, transport};

pub const FCM_URL: &str = "https://fcm.googleapis.com";
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";

#[derive(Deserialize)]
struct ServiceAccount {
    project_id: Option<String>,
    client_email: String,
    private_key: String,
    #[serde(default = "default_token_uri")]
    token_uri: String,
}

fn default_token_uri() -> String {
    "https://oauth2.googleapis.com/token".to_string()
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: u64,
    exp: u64,
}

#[derive(Deserialize)]
struct AccessToken {
    access_token: String,
    expires_in: u64,
}

pub struct Fcm {
    client: reqwest::Client,
    account: ServiceAccount,
    key: EncodingKey,
    send_url: String,
    access: Mutex<Option<(String, Instant)>>,
}

impl Fcm {
    /// `base_url` is [`FCM_URL`] outside tests.
    pub fn new(service_account_json: &str, project_id: Option<&str>, base_url: &str) -> Result<Self, String> {
        let account: ServiceAccount =
            serde_json::from_str(service_account_json).map_err(|_| "the service account is not valid JSON")?;
        let project = project_id
            .map(str::to_string)
            .or_else(|| account.project_id.clone())
            .ok_or("no project id: set FCM_PROJECT_ID")?;
        let key = EncodingKey::from_rsa_pem(account.private_key.as_bytes())
            .map_err(|_| "the service account private key is not an RSA PEM")?;

        Ok(Self {
            client: http_client(),
            send_url: format!("{}/v1/projects/{project}/messages:send", base_url.trim_end_matches('/')),
            account,
            key,
            access: Mutex::new(None),
        })
    }

    async fn access_token(&self) -> Result<String, SendError> {
        // Held across the fetch so a batch asks Google once.
        let mut access = self.access.lock().await;
        if let Some((token, expires)) = access.as_ref()
            && Instant::now() < *expires
        {
            return Ok(token.clone());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let claims = Claims {
            iss: &self.account.client_email,
            scope: SCOPE,
            aud: &self.account.token_uri,
            iat: now,
            exp: now + 3600,
        };
        let assertion = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map_err(|_| SendError::Failed("could not sign the FCM assertion".to_string()))?;
        let response = self
            .client
            .post(&self.account.token_uri)
            .form(&[("grant_type", GRANT_TYPE), ("assertion", assertion.as_str())])
            .send()
            .await
            .map_err(transport)?;
        if !response.status().is_success() {
            return Err(SendError::Failed(format!(
                "Google refused the service account ({})",
                response.status().as_u16()
            )));
        }
        let fetched: AccessToken = response.json().await.map_err(transport)?;
        let lifetime = Duration::from_secs(fetched.expires_in.saturating_sub(60));
        *access = Some((fetched.access_token.clone(), Instant::now() + lifetime));

        Ok(fetched.access_token)
    }
}

#[async_trait::async_trait]
impl Sender for Fcm {
    async fn send(&self, message: &Message) -> Result<(), SendError> {
        let token = self.access_token().await?;
        let response = self
            .client
            .post(&self.send_url)
            .bearer_auth(token)
            .json(&payload(message))
            .send()
            .await
            .map_err(transport)?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            *self.access.lock().await = None;
        }
        let error: Value = response.json().await.unwrap_or_default();
        let code = error["error"]["details"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|detail| detail["errorCode"].as_str())
            .or_else(|| error["error"]["status"].as_str())
            .unwrap_or("UNKNOWN");
        // Only this code means the device is gone; others can be the relay's own misconfiguration.
        if code == "UNREGISTERED" {
            return Err(SendError::InvalidToken);
        }

        Err(SendError::Failed(format!("FCM answered {} {code}", status.as_u16())))
    }
}

fn payload(message: &Message) -> Value {
    let data: BTreeMap<String, String> = match serde_json::to_value(&message.data) {
        Ok(Value::Object(fields)) => fields
            .into_iter()
            .map(|(name, value)| match value {
                Value::String(text) => (name, text),
                other => (name, other.to_string()),
            })
            .collect(),
        _ => BTreeMap::new(),
    };
    let mut android = json!({ "priority": "HIGH" });
    if let Some(key) = &message.collapse_key {
        android["collapse_key"] = json!(key);
    }

    json!({
        "message": {
            "token": message.token,
            "notification": { "title": message.title, "body": message.body },
            "data": data,
            "android": android,
        }
    })
}
