//! APNs over HTTP/2 with a provider JWT.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::message::Message;
use crate::sender::{SendError, Sender, http_client, transport};

pub const APNS_URL: &str = "https://api.push.apple.com";
pub const APNS_SANDBOX_URL: &str = "https://api.sandbox.push.apple.com";
/// Apple wants a token between 20 and 60 minutes old at most.
const JWT_LIFETIME: Duration = Duration::from_secs(50 * 60);

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    iat: u64,
}

pub struct ApnsCredentials<'a> {
    pub key_id: &'a str,
    pub team_id: &'a str,
    pub bundle_id: &'a str,
    pub private_key_pem: &'a str,
}

pub struct Apns {
    client: reqwest::Client,
    key_id: String,
    team_id: String,
    bundle_id: String,
    key: EncodingKey,
    base_url: String,
    jwt: Mutex<Option<(String, Instant)>>,
}

impl Apns {
    pub fn new(credentials: ApnsCredentials<'_>, base_url: &str) -> Result<Self, String> {
        let key = EncodingKey::from_ec_pem(credentials.private_key_pem.as_bytes())
            .map_err(|_| "APNS_PRIVATE_KEY_PEM is not an EC PEM")?;

        Ok(Self {
            client: http_client(),
            key_id: credentials.key_id.to_string(),
            team_id: credentials.team_id.to_string(),
            bundle_id: credentials.bundle_id.to_string(),
            key,
            base_url: base_url.trim_end_matches('/').to_string(),
            jwt: Mutex::new(None),
        })
    }

    async fn provider_token(&self) -> Result<String, SendError> {
        let mut jwt = self.jwt.lock().await;
        if let Some((token, made)) = jwt.as_ref()
            && made.elapsed() < JWT_LIFETIME
        {
            return Ok(token.clone());
        }
        let claims = Claims {
            iss: &self.team_id,
            iat: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
        };
        let header = Header {
            kid: Some(self.key_id.clone()),
            ..Header::new(Algorithm::ES256)
        };
        let token = jsonwebtoken::encode(&header, &claims, &self.key)
            .map_err(|_| SendError::Failed("could not sign the APNs token (the key must be P-256)".to_string()))?;
        *jwt = Some((token.clone(), Instant::now()));

        Ok(token)
    }
}

#[async_trait::async_trait]
impl Sender for Apns {
    async fn send(&self, message: &Message) -> Result<(), SendError> {
        let token = self.provider_token().await?;
        let mut request = self
            .client
            .post(format!("{}/3/device/{}", self.base_url, message.token))
            .bearer_auth(token)
            .header("apns-topic", &self.bundle_id)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            // expo-notifications reads a remote notification's data from the `body` key.
            .json(&json!({
                "aps": { "alert": { "title": message.title, "body": message.body }, "sound": "default" },
                "body": message.data,
            }));
        if let Some(key) = &message.collapse_key {
            request = request.header("apns-collapse-id", key);
        }
        let response = request.send().await.map_err(transport)?;
        let status = response.status();
        if status.is_success() {
            return Ok(());
        }
        // Not `BadDeviceToken`: a sandbox/production mix-up reports that for every good token.
        if status == reqwest::StatusCode::GONE {
            return Err(SendError::InvalidToken);
        }
        let error: Value = response.json().await.unwrap_or_default();
        let reason = error["reason"].as_str().unwrap_or("Unknown");

        Err(SendError::Failed(format!("APNs answered {} {reason}", status.as_u16())))
    }
}
