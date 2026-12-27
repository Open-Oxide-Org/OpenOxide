use serde::{Deserialize, Serialize};

const MAX_TOKEN_BYTES: usize = 4096;
const MAX_TITLE_BYTES: usize = 256;
const MAX_BODY_BYTES: usize = 2048;
const MAX_COLLAPSE_KEY_BYTES: usize = 64;
const MAX_DATA_VALUE_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Fcm,
    Apns,
}

/// Where a tap should lead. The only custom fields the relay forwards.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageData {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deployment_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_id: Option<Id>,
    /// Tells a phone signed in to several panels which one sent this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installation_id: Option<String>,
}

/// Accepted as a number or a string; FCM only carries strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Number(u64),
    Text(String),
}

#[derive(Clone, Deserialize)]
pub struct Message {
    pub platform: Platform,
    pub token: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub data: MessageData,
    #[serde(default)]
    pub collapse_key: Option<String>,
}

impl Message {
    /// Names the field at fault, never its value.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.token.is_empty() || self.token.len() > MAX_TOKEN_BYTES {
            return Err("token is empty or too long");
        }
        // The APNs token becomes part of a URL path.
        if self.platform == Platform::Apns && !self.token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("an apns token is hexadecimal");
        }
        if self.title.is_empty() || self.title.len() > MAX_TITLE_BYTES {
            return Err("title is empty or too long");
        }
        if self.body.len() > MAX_BODY_BYTES {
            return Err("body is too long");
        }
        if let Some(key) = &self.collapse_key
            && (key.len() > MAX_COLLAPSE_KEY_BYTES || !key.bytes().all(|byte| byte.is_ascii_graphic()))
        {
            return Err("collapse_key must be at most 64 printable ASCII characters");
        }
        let texts = [&self.data.route, &self.data.installation_id];
        let ids = [
            &self.data.notification_id,
            &self.data.deployment_id,
            &self.data.service_id,
            &self.data.server_id,
        ];
        let long_id = ids
            .into_iter()
            .flatten()
            .any(|id| matches!(id, Id::Text(text) if text.len() > MAX_DATA_VALUE_BYTES));
        if long_id
            || texts
                .into_iter()
                .flatten()
                .any(|text| text.len() > MAX_DATA_VALUE_BYTES)
        {
            return Err("a data value is too long");
        }

        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeStatus {
    Sent,
    InvalidToken,
    NotConfigured,
    Invalid,
    Failed,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Outcome {
    /// Position in the request, so tokens are never echoed back.
    pub index: usize,
    pub status: OutcomeStatus,
    pub success: bool,
    pub invalid_token: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SendResponse {
    pub results: Vec<Outcome>,
}
