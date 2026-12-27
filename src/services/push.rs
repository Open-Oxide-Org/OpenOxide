//! Sends a new inbox notification to the recipient's phones through the push relay.

use std::collections::BTreeMap;

use laravel::http::client;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::config::services::PushRelay;
use crate::models::{ApiToken, DevicePlatform, InAppNotification, PushDevice, PushProvider, Workspace};

/// The most messages the relay takes in one request.
const BATCH: usize = 100;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum RelayPlatform {
    Fcm,
    Apns,
}

impl From<DevicePlatform> for RelayPlatform {
    fn from(platform: DevicePlatform) -> Self {
        match platform {
            DevicePlatform::Android => Self::Fcm,
            DevicePlatform::Ios => Self::Apns,
        }
    }
}

/// The app screen a tap opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    DeploymentLog { deployment: u64, service: u64 },
    Service(u64),
    Server(u64),
    Inbox,
}

impl Destination {
    /// The panel links a deployment to its service and names the deployment only in the title.
    pub fn of(url: Option<&str>, title: &str) -> Self {
        let mut segments = url.unwrap_or_default().split(['/', '?', '#']).skip(1);
        let resource = segments.next();
        let Some(id) = segments.next().and_then(|id| id.parse().ok()) else {
            return Self::Inbox;
        };
        let deployment = title
            .strip_prefix("Deployment #")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|number| number.parse().ok());

        match (resource, deployment) {
            (Some("services"), Some(deployment)) => Self::DeploymentLog {
                deployment,
                service: id,
            },
            (Some("services"), None) => Self::Service(id),
            (Some("servers"), _) => Self::Server(id),
            _ => Self::Inbox,
        }
    }

    pub fn route(self) -> String {
        match self {
            Self::DeploymentLog { deployment, .. } => format!("/logs/{deployment}?kind=deployment"),
            Self::Service(id) => format!("/services/{id}"),
            Self::Server(id) => format!("/servers/{id}"),
            Self::Inbox => "/notifications".to_string(),
        }
    }
}

#[derive(Clone, Serialize)]
struct Data {
    route: String,
    notification_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    deployment_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    server_id: Option<u64>,
    installation_id: String,
}

#[derive(Serialize)]
struct Message<'a> {
    platform: RelayPlatform,
    token: &'a str,
    title: &'a str,
    body: &'a str,
    data: Data,
    collapse_key: &'a str,
}

#[derive(Serialize)]
struct Batch<'a> {
    messages: Vec<Message<'a>>,
}

#[derive(Deserialize)]
struct Reply {
    results: Vec<Outcome>,
}

#[derive(Deserialize)]
struct Outcome {
    index: usize,
    invalid_token: bool,
}

/// Returns at once; a slow or broken relay never holds up the work being reported.
pub fn dispatch(notification: &InAppNotification) {
    let config = laravel::config().section::<PushRelay>().clone();
    let Some(url) = config.url.filter(|url| !url.trim().is_empty()) else {
        return;
    };
    let notification = notification.clone();
    // Not a queued job: it would wait behind deployments that run for many minutes.
    drop(laravel::task::spawn(async move {
        let token = config.auth_token.filter(|token| !token.is_empty());
        if let Err(error) = deliver(&url, token.as_deref(), &notification).await {
            tracing::warn!(notification_id = notification.id, %error, "push notification was not sent");
        }
    }));
}

async fn deliver(url: &str, auth_token: Option<&str>, notification: &InAppNotification) -> laravel::Result<()> {
    let devices = recipients(notification).await?;
    let destination = Destination::of(notification.url.as_deref(), &notification.title);
    let title: String = notification.title.chars().take(60).collect();
    let body: String = plain_message(&notification.body).chars().take(400).collect();
    let collapse_key = format!("notification-{}", notification.id);
    let endpoint = format!("{}/v1/send", url.trim_end_matches('/'));

    for batch in devices.chunks(BATCH) {
        let messages = batch
            .iter()
            .map(|device| Message {
                platform: device.platform.into(),
                token: device.push_token.as_str(),
                title: &title,
                body: &body,
                data: data(notification.id, destination, &device.installation_id),
                collapse_key: &collapse_key,
            })
            .collect();
        let mut request = client::post(endpoint.as_str())
            .json(Batch { messages })
            .timeout(15.seconds());
        if let Some(token) = auth_token {
            request = request.token(token);
        }
        let response = request.await?;
        let status = response.status();
        // A 503 still lists an outcome per message; other refusals do not.
        let Ok(reply) = response.json::<Reply>() else {
            tracing::warn!(%status, "the push relay refused the notification");
            continue;
        };
        for outcome in reply.results.iter().filter(|outcome| outcome.invalid_token) {
            if let Some(device) = batch.get(outcome.index) {
                forget(device).await?;
            }
        }
    }

    Ok(())
}

/// The recipient's phones in the notification's workspace, while they still belong to it.
async fn recipients(notification: &InAppNotification) -> laravel::Result<Vec<PushDevice>> {
    let Some(workspace_id) = notification.workspace_id else {
        return Ok(Vec::new());
    };
    let Some(workspace) = Workspace::find(workspace_id).await? else {
        return Ok(Vec::new());
    };
    if workspace.role_of(notification.user_id).await?.is_none() {
        return Ok(Vec::new());
    }
    let devices = PushDevice::query()
        .filter(
            PushDevice::user_id.eq(notification.user_id)
                & PushDevice::workspace_id.eq(workspace_id)
                & PushDevice::provider.eq(PushProvider::OpenoxideRelay),
        )
        .get()
        .await?;

    let mut active = Vec::new();
    for device in devices {
        let token = ApiToken::find(device.api_token_id).await?;
        if token.is_some_and(|token| !token.is_expired()) {
            active.push(device);
        }
    }

    Ok(active)
}

fn data(notification_id: u64, destination: Destination, installation_id: &str) -> Data {
    let (deployment_id, service_id, server_id) = match destination {
        Destination::DeploymentLog { deployment, service } => (Some(deployment), Some(service), None),
        Destination::Service(id) => (None, Some(id), None),
        Destination::Server(id) => (None, None, Some(id)),
        Destination::Inbox => (None, None, None),
    };

    Data {
        route: destination.route(),
        notification_id,
        deployment_id,
        service_id,
        server_id,
        installation_id: installation_id.to_string(),
    }
}

/// Deletes a device the provider no longer knows, unless the phone has registered anew meanwhile.
async fn forget(stale: &PushDevice) -> laravel::Result<()> {
    if let Some(device) = PushDevice::find(stale.id).await?
        && device.push_token.as_str() == stale.push_token.as_str()
    {
        device.delete().await?;
    }

    Ok(())
}

/// Panel messages name the code that refused a request, which means nothing on a phone. The same
/// rules as the mobile app's `plainMessage`.
pub fn plain_message(text: &str) -> String {
    let mut kept = BTreeMap::new();
    let mut open = None;
    for (at, character) in text.char_indices() {
        match character {
            '(' => open = Some(at),
            ')' => {
                if let Some(start) = open.take()
                    && quotes_a_path(&text[start..at])
                {
                    kept.insert(text[..start].trim_end().len(), at + 1);
                }
            }
            _ => {}
        }
    }
    let mut without = String::new();
    let mut from = 0;
    for (start, end) in kept {
        without.push_str(&text[from..start]);
        from = end;
    }
    without.push_str(&text[from..]);

    unquote(&without).trim().to_string()
}

fn quotes_a_path(text: &str) -> bool {
    text.split('`').skip(1).step_by(2).any(|quoted| quoted.contains("::")) && text.matches('`').count() >= 2
}

/// Drops backticks, and keeps only the last segment of a quoted path.
fn unquote(text: &str) -> String {
    let parts: Vec<&str> = text.split('`').collect();
    let mut plain = String::new();
    for (index, part) in parts.iter().enumerate() {
        let quoted = index % 2 == 1;
        if quoted && index + 1 == parts.len() {
            plain.push('`');
        }
        let is_path = !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':');
        match part.rsplit("::").next() {
            Some(last) if quoted && is_path && index + 1 < parts.len() => plain.push_str(last),
            _ => plain.push_str(part),
        }
    }

    plain
}
